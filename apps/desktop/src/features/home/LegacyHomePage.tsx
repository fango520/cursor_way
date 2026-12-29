import { useCallback, useEffect, useRef, useState } from "react";
import { exit } from "@tauri-apps/plugin-process";
import { useLocation } from "react-router-dom";
import { api, type HostsStatus, type LicenseStatus, type LicenseUsageRecord, type LicenseUsageSummary, type PluginRuntimePhase } from "../../shared/api";
import { currentAppVersion } from "../../shared/native/appLifecycle";
import { appStore, useAppStore } from "../../shared/store/appStore";
import { PageLayout } from "../../shell/layout/PageLayout";
import { VirtualPage } from "../../shell/layout/VirtualPage";
import { ConfirmDialog } from "../../shared/ui/ConfirmDialog";
import { Icon } from "../../shared/ui/Icon";
import { Modal } from "../../shared/ui/Modal";
import { useMessage } from "../../shared/ui/message";
import {
  activityIcon,
  bellIcon,
  boxesIcon,
  bookOpenIcon,
  chevronRightIcon,
  circleCheckIcon,
  circleInfoIcon,
  clockIcon,
  copyIcon,
  gaugeIcon,
  headsetIcon,
  keyRoundIcon,
  lockIcon,
  powerIcon,
  providerIcon,
  refreshCwIcon,
  shieldCheckIcon,
  slidersHorizontalIcon,
  triangleAlertIcon,
  unlinkIcon,
  zapIcon,
} from "../../shared/ui/icons";
import styles from "./LegacyHomePage.module.scss";
import { DiagnosticsPanel } from "../settings/DiagnosticsPanel";
import { DetailRetentionSetting } from "../settings/DetailRetentionSetting";
import { CursorModelTestPanel } from "../models/CursorModelTestPanel";
import { CursorVersionDialog } from "./CursorVersionDialog";

type DialogKind = "announcement" | "system-announcement" | "after-sales" | "legal" | "settings" | "cursor-version" | "usage" | "network" | "model-test" | "hosts" | "ca" | null;
type LegalKey = "agreement" | "privacy";

type UsageRecordView = {
  createdAt: string;
  kind: string;
  status: string;
  requestId: string;
  modelCallId: string;
  conversationId: string;
  runtimeModelId: string;
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
  totalTokens: number;
  totalCost: number;
  durationMs: number;
  usagePresent: boolean;
};

type ResetLogEntry = {
  level: "info" | "success" | "error";
  text: string;
};

const CODE_HISTORY_KEY = "cursor-way:license-code-history:v1";
const ANNOUNCEMENT_DAY_KEY = "cursor-way:announcement-last-shown-date:v1";
const LEGAL_AGREEMENT_KEY = "cursor-client:agreements:v1";
const CODE_HISTORY_LIMIT = 10;

function normalizedKey(value: string) {
  return value.toLowerCase().replaceAll("_", "");
}

function dataText(source: unknown, ...keys: string[]): string {
  const wanted = new Set(keys.map(normalizedKey));
  const visit = (value: unknown): string => {
    if (Array.isArray(value)) {
      for (const item of value) {
        const text = visit(item);
        if (text) return text;
      }
      return "";
    }
    if (!value || typeof value !== "object") return "";
    for (const [key, child] of Object.entries(value)) {
      if (wanted.has(normalizedKey(key)) && typeof child === "string" && child.trim()) return child.trim();
      const nested = visit(child);
      if (nested) return nested;
    }
    return "";
  };
  return visit(source);
}

function dataUrl(source: unknown, ...keys: string[]): string {
  const value = dataText(source, ...keys);
  if (!value) return "";
  try {
    const url = new URL(value);
    return url.protocol === "http:" || url.protocol === "https:" ? url.toString() : "";
  } catch {
    return "";
  }
}

function dataNumber(source: unknown, ...keys: string[]): number | null {
  const wanted = new Set(keys.map(normalizedKey));
  const visit = (value: unknown): number | null => {
    if (Array.isArray(value)) {
      for (const item of value) {
        const number = visit(item);
        if (number !== null) return number;
      }
      return null;
    }
    if (!value || typeof value !== "object") return null;
    for (const [key, child] of Object.entries(value)) {
      if (wanted.has(normalizedKey(key))) {
        const number = typeof child === "number" ? child : typeof child === "string" ? Number(child) : Number.NaN;
        if (Number.isFinite(number)) return number;
      }
      const nested = visit(child);
      if (nested !== null) return nested;
    }
    return null;
  };
  return visit(source);
}

function licensedModelCount(source: unknown): number {
  if (!source || typeof source !== "object") return 0;
  const groups = (source as Record<string, unknown>).model_groups;
  if (!Array.isArray(groups)) return 0;
  return groups.reduce((total, group) => {
    if (!group || typeof group !== "object") return total;
    const value = (group as Record<string, unknown>).model_count;
    return total + (typeof value === "number" && Number.isFinite(value) ? Math.max(0, value) : 0);
  }, 0);
}

function readCodeHistory(): string[] {
  try {
    const raw = localStorage.getItem(CODE_HISTORY_KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : [];
    if (!Array.isArray(parsed)) return [];
    return parsed.filter((item): item is string => typeof item === "string" && Boolean(item.trim()))
      .filter((item, index, items) => items.indexOf(item) === index)
      .slice(0, CODE_HISTORY_LIMIT);
  } catch {
    return [];
  }
}

function persistCodeHistory(history: string[]) {
  try { localStorage.setItem(CODE_HISTORY_KEY, JSON.stringify(history.slice(0, CODE_HISTORY_LIMIT))); }
  catch { /* Card history is optional local convenience state. */ }
}

function localDay() {
  const now = new Date();
  return `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, "0")}-${String(now.getDate()).padStart(2, "0")}`;
}

function hasAcceptedLegalAgreement() {
  try {
    const raw = localStorage.getItem(LEGAL_AGREEMENT_KEY);
    if (!raw) return false;
    const record: unknown = JSON.parse(raw);
    return Boolean(record && typeof record === "object" && (record as Record<string, unknown>).accepted === true && (record as Record<string, unknown>).version === "v1");
  } catch {
    return false;
  }
}

function maskCode(code: string) {
  const value = code.trim();
  if (value.length <= 8) return value ? "***" : "";
  return `${value.slice(0, 4)}****${value.slice(-4)}`;
}

function licenseErrorMessage(cause: unknown) {
  const value = cause instanceof Error ? cause.message : String(cause);
  return value.replace(/^(?:provider|configuration|protocol) error:\s*/i, "");
}

function isLicenseOccupiedError(value: string) {
  const normalized = value.toLowerCase();
  return normalized.includes("占用")
    || normalized.includes("已绑定")
    || normalized.includes("被绑定")
    || normalized.includes("already bound")
    || normalized.includes("occupied")
    || normalized.includes("device already");
}

function waitForUi(milliseconds: number) {
  return new Promise<void>((resolve) => window.setTimeout(resolve, milliseconds));
}

function pluginRuntimePhaseLabel(phase: PluginRuntimePhase | null) {
  switch (phase) {
    case "checking": return t("检查运行时");
    case "downloading": return t("下载运行时");
    case "verifying": return t("校验运行时");
    case "installing": return t("安装运行时");
    case "validating": return t("验证运行时");
    default: return t("准备运行时");
  }
}

function usageText(record: LicenseUsageRecord, ...keys: (keyof LicenseUsageRecord)[]) {
  for (const key of keys) {
    const value = record[key];
    if (typeof value === "string" && value.trim()) return value.trim();
  }
  return "";
}

function usageNumber(record: LicenseUsageRecord, ...keys: (keyof LicenseUsageRecord)[]) {
  for (const key of keys) {
    const value = record[key];
    const number = typeof value === "number" ? value : typeof value === "string" ? Number(value) : Number.NaN;
    if (Number.isFinite(number)) return Math.max(0, number);
  }
  return 0;
}

function usageBoolean(record: LicenseUsageRecord, ...keys: (keyof LicenseUsageRecord)[]) {
  for (const key of keys) {
    const value = record[key];
    if (typeof value === "boolean") return value;
    if (typeof value === "number") return value !== 0;
    if (typeof value === "string") return /^(?:1|true)$/i.test(value.trim());
  }
  return false;
}

function normalizeUsageRecord(record: LicenseUsageRecord): UsageRecordView {
  const inputTokens = usageNumber(record, "input_tokens", "inputTokens");
  const outputTokens = usageNumber(record, "output_tokens", "outputTokens");
  const cacheReadTokens = usageNumber(record, "cache_read_tokens", "cacheReadTokens");
  const cacheWriteTokens = usageNumber(record, "cache_write_tokens", "cacheWriteTokens");
  return {
    createdAt: usageText(record, "created_at", "createdAt"),
    kind: usageText(record, "kind"),
    status: usageText(record, "status"),
    requestId: usageText(record, "request_id", "requestId"),
    modelCallId: usageText(record, "model_call_id", "modelCallId"),
    conversationId: usageText(record, "conversation_id", "conversationId"),
    runtimeModelId: usageText(record, "runtime_model_id", "runtimeModelId"),
    inputTokens,
    outputTokens,
    cacheReadTokens,
    cacheWriteTokens,
    totalTokens: usageNumber(record, "total_tokens", "totalTokens") || inputTokens + outputTokens + cacheReadTokens + cacheWriteTokens,
    totalCost: usageNumber(record, "total_cost", "totalCost"),
    durationMs: usageNumber(record, "duration_ms", "durationMs"),
    usagePresent: usageBoolean(record, "usage_present", "usagePresent"),
  };
}

function formatUsageTime(value: string) {
  if (!value) return "-";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  const pad = (part: number) => String(part).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

function formatUsageKind(value: string) {
  return value === "turn_finalized" ? t("回合") : t("请求");
}

function formatUsageStatus(record: UsageRecordView) {
  switch (record.status.toLowerCase()) {
    case "completed": return t("完成");
    case "canceled": return t("已取消");
    case "failed": return t("失败");
    case "provider_error": return t("错误");
    default: return record.status || (record.usagePresent ? t("完成") : t("无用量"));
  }
}

function isExpiringSoon(license: LicenseStatus, expiresText: string): boolean {
  if (!license.activated) return false;
  const raw = expiresText !== "-" ? expiresText : (license.access_token_expires_at || "");
  if (!raw) return false;
  const target = Date.parse(raw);
  if (Number.isNaN(target)) return false;
  const diffHours = (target - Date.now()) / (1000 * 60 * 60);
  return diffHours > 0 && diffHours <= 72;
}

function getLicenseBadge(license: LicenseStatus, isBusy: boolean, expiringSoon: boolean) {
  if (isBusy) {
    return {
      text: t("同步中…"),
      style: styles.syncing,
      spinning: true,
    };
  }
  if (license.status === "quota_exceeded") {
    return {
      text: t("额度已用完"),
      style: styles.warning,
      spinning: false,
    };
  }
  if (license.status === "expired") {
    return {
      text: t("已过期"),
      style: styles.expired,
      spinning: false,
    };
  }
  if (license.activated) {
    if (expiringSoon) {
      return {
        text: t("即将到期"),
        style: styles.warning,
        spinning: false,
      };
    }
    return {
      text: t("已激活"),
      style: styles.active,
      spinning: false,
    };
  }
  if (license.status && license.status !== "inactive") {
    return {
      text: t("授权失效"),
      style: styles.expired,
      spinning: false,
    };
  }
  return {
    text: t("未激活"),
    style: styles.inactive,
    spinning: false,
  };
}

function legalDocument(key: LegalKey) {
  if (key === "privacy") {
    return {
      title: t("隐私政策"),
      intro: t("我们重视您的隐私，并会在必要范围内收集和使用信息。"),
      sections: [
        { title: t("1. 可能收集的信息"), items: [t("激活码、授权状态、设备解绑状态、软件版本和服务状态。"), t("设备标识、运行环境、错误日志、崩溃信息和请求失败信息。"), t("使用量统计、请求次数和服务所需的必要操作记录。")] },
        { title: t("2. 使用目的"), items: [t("用于身份校验、授权激活、设备管理、服务连接和功能交付。"), t("用于统计用量、排查故障、定位异常和提供售后支持。"), t("用于安全风控、异常检测和保障服务稳定。")] },
        { title: t("3. 存储与共享"), paragraphs: [t("相关数据可能保存在本地配置、应用存储和服务端记录中，保留期限以业务需要和法律要求为准。"), t("除法律法规要求、您主动授权或实现服务所必需外，不会向无关第三方出售您的个人信息。")] },
        { title: t("4. 联系我们"), paragraphs: [t("如您需要访问、更正或删除个人信息，可通过软件内售后入口联系我们。")] },
      ],
    };
  }
  return {
    title: t("用户协议"),
    intro: t("在您开始使用本软件前，请先阅读并同意以下条款。"),
    sections: [
      { title: t("1. 服务说明"), paragraphs: [t("本软件用于提供授权、服务连接、使用统计、设备管理和相关辅助功能，实际可用功能以当前版本和服务器配置为准。"), t("软件可能因版本更新、网络状态、第三方服务变更或服务器策略调整而发生功能变化、中断或停止。")] },
      { title: t("2. 使用规范"), items: [t("您应保证提交的激活码、设备信息和其他资料真实、合法、有效。"), t("您不得逆向、破解、篡改、绕过授权校验或干扰软件正常运行。"), t("您不得利用本软件从事违法违规或侵害他人权益的行为。")] },
      { title: t("3. 授权与设备"), paragraphs: [t("授权、设备绑定、设备解绑和使用次数等数据可能与服务端同步，用于身份识别、风控控制和售后支持。")] },
      { title: t("4. 风险与免责"), items: [t("软件按现有状态提供，不对持续可用、无错误、无中断作出绝对保证。"), t("您应自行判断并承担使用软件及其输出结果的业务风险。")] },
    ],
  };
}

export function LegacyHomePage() {
  const { license, cursorHarness, cursorBusy, models } = useAppStore();
  const location = useLocation();
  const quotaExceeded = license.status === "quota_exceeded";
  const authorized = license.activated || quotaExceeded;
  const message = useMessage();
  const [code, setCode] = useState("");
  const [history, setHistory] = useState(readCodeHistory);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [dialog, setDialog] = useState<DialogKind>(null);
  const [legalKey, setLegalKey] = useState<LegalKey>("agreement");
  const [unbindOpen, setUnbindOpen] = useState(false);
  const [unbindCode, setUnbindCode] = useState("");
  const [usageRecords, setUsageRecords] = useState<UsageRecordView[]>([]);
  const [usageTotal, setUsageTotal] = useState(0);
  const [usagePage, setUsagePage] = useState(1);
  const [usageSnapshotId, setUsageSnapshotId] = useState("");
  const [usageLoading, setUsageLoading] = useState(false);
  const [usageError, setUsageError] = useState("");
  const [usageSummary, setUsageSummary] = useState<LicenseUsageSummary | null>(null);
  const [version, setVersion] = useState("2.2.0");
  const [agreementAccepted, setAgreementAccepted] = useState(hasAcceptedLegalAgreement);
  const [agreementChecked, setAgreementChecked] = useState(false);
  const [pluginResetting, setPluginResetting] = useState(false);
  const [resetConfirmOpen, setResetConfirmOpen] = useState(false);
  const [resetLogOpen, setResetLogOpen] = useState(false);
  const [resetLog, setResetLog] = useState<ResetLogEntry[]>([]);
  const [hostsStatus, setHostsStatus] = useState<HostsStatus | null>(null);
  const [hostsBusy, setHostsBusy] = useState(false);
  const [caCommand, setCaCommand] = useState<string | null>(null);
  const [confirmRestartCursor, setConfirmRestartCursor] = useState(false);
  const codeFieldRef = useRef<HTMLDivElement>(null);
  const licenseSyncFailureRef = useRef("");
  const licenseSyncRequestRef = useRef<Promise<void> | null>(null);
  const reportLicenseSyncFailure = useCallback((cause: unknown) => {
    const error = licenseErrorMessage(cause);
    if (licenseSyncFailureRef.current !== error) {
      message(error, { duration: 5_000 });
    }
    licenseSyncFailureRef.current = error;
  }, [message]);
  const syncLicense = useCallback(() => {
    if (licenseSyncRequestRef.current) return licenseSyncRequestRef.current;
    const request = api.syncLicense()
      .then((next) => {
        licenseSyncFailureRef.current = "";
        appStore.setLicense(next);
      })
      .catch(reportLicenseSyncFailure)
      .finally(() => {
        if (licenseSyncRequestRef.current === request) {
          licenseSyncRequestRef.current = null;
        }
      });
    licenseSyncRequestRef.current = request;
    return request;
  }, [reportLicenseSyncFailure]);

  useEffect(() => {
    let cancelled = false;
    void appStore.refresh().then(() => {
      if (cancelled) return;
      const currentLicense = appStore.getSnapshot().license;
      if (currentLicense.activated || currentLicense.status === "quota_exceeded") {
        void syncLicense();
      }
    });
    void currentAppVersion().then(setVersion).catch(() => undefined);
    return () => { cancelled = true; };
  }, [syncLicense]);

  useEffect(() => {
    if (location.pathname === "/" && cursorHarness?.restart_required && cursorHarness.cursor_running) {
      setConfirmRestartCursor(true);
    }
  }, [cursorHarness?.restart_required, cursorHarness?.cursor_running, location.pathname]);

  useEffect(() => {
    if (!authorized) return;
    const delay = Math.max(60, license.poll_interval_seconds || 60) * 1000;
    const timer = window.setInterval(syncLicense, delay);
    return () => window.clearInterval(timer);
  }, [authorized, license.poll_interval_seconds, syncLicense]);

  useEffect(() => {
    if (!authorized) {
      setUsageSummary(null);
      return;
    }
    let cancelled = false;
    setUsageSummary(null);
    void api.licenseUsageRecords({ page: 1, page_size: 1 })
      .then((result) => {
        if (!cancelled) setUsageSummary(result.summary ?? null);
      })
      .catch(() => {
        if (!cancelled) setUsageSummary(null);
      });
    return () => { cancelled = true; };
  }, [authorized, license.synced_at_ms]);

  useEffect(() => {
    if (!historyOpen) return;
    const onPointerDown = (event: MouseEvent) => {
      if (codeFieldRef.current && !codeFieldRef.current.contains(event.target as Node)) {
        setHistoryOpen(false);
      }
    };
    document.addEventListener("mousedown", onPointerDown);
    return () => document.removeEventListener("mousedown", onPointerDown);
  }, [historyOpen]);

  const remoteData = license.data ?? {};
  const announcement = dataText(remoteData, "announcement", "content") || t("暂无公告");
  const announcementTitle = dataText(remoteData, "notice_title", "announcement_title", "title") || t("今日公告");
  const systemAnnouncement = dataText(remoteData, "system_announcement");
  const afterSales = dataText(remoteData, "after_sale_detail", "afterSales", "after_sale") || t("暂未配置售后联系方式");
  const helpUrl = dataUrl(remoteData, "help_url");
  const purchaseUrl = dataUrl(remoteData, "purchase_url");
  const licenseServerIp = dataText(remoteData, "license_server_ip", "licenseServerIp", "server_ip", "serverIp", "host_ip", "hostIp");
  const modelServerIp = dataText(remoteData, "model_server_ip", "modelServerIp", "model_host_ip", "modelHostIp");
  const expiresAt = dataText(remoteData, "expires_at", "expiresAt", "license_expires_at") || license.access_token_expires_at || "-";
  const serviceRunning = cursorHarness?.integration === "enabled" && cursorHarness.settings_applied;
  const licensedGroups = Array.isArray(remoteData.model_groups) ? remoteData.model_groups.length : 0;
  const configuredModels = licensedModelCount(remoteData) || cursorHarness?.configured_models || 0;
  const summaryValue = (...keys: string[]) => dataNumber(usageSummary, ...keys);
  const reportedCacheRate = summaryValue("cache_hit_rate", "cacheHitRate");
  const cacheRate = reportedCacheRate === null
    ? null
    : Math.min(100, Math.max(0, reportedCacheRate <= 1 ? reportedCacheRate * 100 : reportedCacheRate));
  const turnsTotal = summaryValue("turns_total", "turnsTotal", "provider_calls_total", "providerCallsTotal", "request_count", "requestCount");
  const totalTokens = summaryValue("total_tokens", "totalTokens")
    ?? ["input_tokens", "output_tokens", "cache_read_tokens", "cache_write_tokens"]
      .map((field) => summaryValue(field, field.replace(/_([a-z])/g, (_, letter: string) => letter.toUpperCase()))
        ?? 0)
      .reduce((total, value) => total + value, 0);
  const totalAmount = dataNumber(remoteData, "total_amount", "totalAmount");
  const usedAmount = dataNumber(remoteData, "used_amount", "usedAmount");
  const reportedUsagePercent = dataNumber(remoteData, "usage_percent", "usagePercent");
  const usagePercent = Math.min(100, Math.max(0, reportedUsagePercent ?? (totalAmount && usedAmount !== null ? (usedAmount / totalAmount) * 100 : 0)));
  const legalDoc = legalDocument(legalKey);
  const dialogTitle = dialog === "announcement"
    ? announcementTitle
    : dialog === "system-announcement"
    ? t("系统公告")
    : dialog === "after-sales"
    ? t("联系售后")
    : "";
  const expiringSoon = isExpiringSoon(license, expiresAt);
  const badge = getLicenseBadge(license, busy, expiringSoon);

  useEffect(() => {
    if (!agreementAccepted || !authorized || localStorage.getItem(ANNOUNCEMENT_DAY_KEY) === localDay()) return;
    localStorage.setItem(ANNOUNCEMENT_DAY_KEY, localDay());
    setDialog("announcement");
  }, [agreementAccepted, authorized]);

  const rememberCode = (value: string) => {
    const next = [value, ...history.filter((item) => item !== value)].slice(0, CODE_HISTORY_LIMIT);
    setHistory(next);
    persistCodeHistory(next);
  };

  const runLicense = async (
    action: () => Promise<LicenseStatus>,
    success: string,
    stopService = false,
    onError?: (error: string) => void,
  ) => {
    setBusy(true);
    try {
      if (stopService && serviceRunning) {
        const stopped = await appStore.setCursorEnabled(false);
        if (!stopped || stopped.settings_applied) {
          throw new Error(appStore.getSnapshot().error || t("停止服务失败，授权状态未更改"));
        }
      }
      const next = await action();
      appStore.setLicense(next);
      message(success);
      return true;
    } catch (cause) {
      const error = licenseErrorMessage(cause);
      if (onError) onError(error);
      else message(error, { duration: 5_000 });
      return false;
    } finally {
      setBusy(false);
    }
  };

  const activate = async () => {
    const value = code.trim();
    if (!value) { message(t("请输入激活码")); return; }
    rememberCode(value);
    setHistoryOpen(false);
    if (await runLicense(
      () => api.activateLicense(value),
      t("激活成功"),
      false,
      (error) => {
        if (isLicenseOccupiedError(error)) {
          message(t("激活码已被占用，请点击激活码旁边的小图标解绑后再激活。"), { duration: 7_000 });
        } else {
          message(error, { duration: 5_000 });
        }
      },
    )) {
      setCode("");
      if (appStore.getSnapshot().cursorHarness?.ca !== "ready") void openCaDialog(true);
      await syncLicense();
      void appStore.refresh();
    }
  };

  const logout = async () => {
    if (await runLicense(() => api.logoutLicense(), t("已退出授权"), true)) {
      setCode("");
      await appStore.refresh();
    }
  };

  const sync = async () => {
    if (await runLicense(() => api.syncLicense(), t("授权状态已同步"))) {
      await appStore.refresh();
    }
  };

  const unbind = async () => {
    const value = unbindCode.trim();
    if (!value) { message(t("请输入激活码")); return; }
    if (await runLicense(() => api.unbindLicense(value), t("设备已解绑，请重新激活"), true)) {
      setUnbindCode("");
      setUnbindOpen(false);
      await appStore.refresh();
    }
  };

  const loadUsageRecords = async (page: number, snapshotId: string) => {
    setUsageLoading(true);
    setUsageError("");
    try {
      const result = await api.licenseUsageRecords({ page, page_size: 10, snapshot_id: snapshotId || undefined });
      setUsageRecords(result.items.map(normalizeUsageRecord));
      setUsageTotal(Math.max(result.items.length, Number(result.total) || 0));
      setUsagePage(Math.max(1, Number(result.page) || page));
      setUsageSnapshotId(result.snapshot_id || snapshotId);
    } catch (cause) {
      setUsageError(licenseErrorMessage(cause));
    } finally {
      setUsageLoading(false);
    }
  };

  const openUsageDetails = () => {
    if (!authorized) {
      message(t("请激活软件后查看使用详情"));
      return;
    }
    setDialog("usage");
    setUsageSnapshotId("");
    void loadUsageRecords(1, "");
  };

  const startService = async () => {
    if (cursorHarness?.ca !== "ready") {
      await openCaDialog(true);
      message(t("请先完成 CA 证书安装，再启动服务"), { duration: 5_000 });
      return;
    }
    if (cursorHarness?.cursor_running && !cursorHarness.settings_applied) {
      setConfirmRestartCursor(true);
      return;
    }
    await enableService(false);
  };

  const enableService = async (restartCursor: boolean) => {
    const next = await appStore.setCursorEnabled(true, restartCursor);
    if (!next) {
      message(appStore.getSnapshot().error || t("服务状态更新失败"), { duration: 5_000 });
      return;
    }
    if (next.restart_required) {
      setConfirmRestartCursor(true);
      return;
    }
    message(next.settings_applied ? t("服务已启动") : t("服务已停止"));
  };

  const restartCursor = async () => {
    setConfirmRestartCursor(false);
    await enableService(true);
  };

  const stopService = async () => {
    const next = await appStore.setCursorEnabled(false);
    if (!next) {
      message(appStore.getSnapshot().error || t("服务状态更新失败"), { duration: 5_000 });
      return;
    }
    message(t("服务已停止"));
  };

  const copyCode = async () => {
    if (!license.license_code_masked) return;
    try {
      await api.copyLicenseCode();
      message(t("授权标识已复制"));
    } catch (cause) {
      message(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const openRemoteUrl = async (url: string, missingMessage: string) => {
    if (!url) {
      message(missingMessage);
      return;
    }
    try {
      await api.openExternalUrl(url);
    } catch (cause) {
      message(cause instanceof Error ? cause.message : String(cause), { duration: 5_000 });
    }
  };

  const openPurchase = async () => {
    if (!authorized) {
      message(t("购买卡密请联系QQ官方群主"), { duration: 2_200 });
      return;
    }
    await openRemoteUrl(purchaseUrl, t("未配置购买链接"));
  };

  const resetPlugins = async () => {
    if (pluginResetting) return;
    setResetConfirmOpen(false);
    setResetLog([]);
    setResetLogOpen(true);
    setPluginResetting(true);
    const appendLog = (level: ResetLogEntry["level"], text: string) => {
      setResetLog((current) => [...current, { level, text }]);
    };
    appendLog("info", t("开始插件重置"));
    await waitForUi(80);
    appendLog("info", t("停止插件进程"));
    await waitForUi(80);
    appendLog("info", t("清理 OAuth 会话"));
    await waitForUi(80);
    appendLog("info", t("清空插件发现缓存"));
    await waitForUi(80);
    appendLog("info", t("清空插件状态和模型配置"));
    await waitForUi(80);
    appendLog("info", t("清理并重建运行时目录"));
    const runtime = await appStore.resetPluginRuntime();
    if (!runtime) {
      const error = appStore.getSnapshot().error || t("插件重置失败");
      appendLog("error", t("插件重置失败：{error}", { error }));
      setPluginResetting(false);
      message(error, { duration: 5_000 });
      return;
    }
    appendLog("success", t("插件配置和运行时目录已清理"));
    appendLog("info", t("重新初始化默认运行时"));

    let latest = runtime;
    let lastPhase: PluginRuntimePhase | null = null;
    for (let attempt = 0; attempt < 60 && latest.state === "initializing"; attempt += 1) {
      if (latest.phase && latest.phase !== lastPhase) {
        lastPhase = latest.phase;
        appendLog("info", t("插件运行时初始化中：{phase}", { phase: pluginRuntimePhaseLabel(latest.phase) }));
      }
      await waitForUi(500);
      latest = await appStore.refreshPluginRuntime() || latest;
    }
    if (latest.state === "ready") {
      appendLog("success", t("插件运行时已就绪"));
      appendLog("success", t("插件重置完成"));
      message(t("插件已重置，默认运行时加载完成"));
    } else if (latest.state === "failed") {
      const error = latest.error || t("插件运行时初始化失败");
      appendLog("error", t("插件重置失败：{error}", { error }));
      message(error, { duration: 5_000 });
    } else {
      appendLog("info", t("插件运行时状态：{state}", { state: latest.state }));
      message(t("插件已重置，正在重新加载默认运行时"));
    }
    setPluginResetting(false);
  };

  const openHostsDialog = async () => {
    setDialog("hosts");
    setHostsBusy(true);
    try {
      setHostsStatus(await api.hostsStatus());
    } catch (cause) {
      message(cause instanceof Error ? cause.message : String(cause), { duration: 5_000 });
    } finally {
      setHostsBusy(false);
    }
  };

  const updateHosts = async (mode: "force" | "restore") => {
    setHostsBusy(true);
    try {
      const status = mode === "force"
        ? await api.forceHosts({
            licenseServerIp: licenseServerIp || hostsStatus?.license_server_ip || undefined,
            modelServerIp: modelServerIp || hostsStatus?.model_server_ip || undefined,
          })
        : await api.restoreHosts();
      setHostsStatus(status);
      message(mode === "force" ? t("强制 HOST 已启用") : t("HOST 已还原"));
    } catch (cause) {
      message(cause instanceof Error ? cause.message : String(cause), { duration: 5_000 });
    } finally {
      setHostsBusy(false);
    }
  };

  const openCaDialog = async (initialize = false) => {
    setDialog("ca");
    if (initialize) {
      const status = await appStore.initializeCursorCa();
      setCaCommand(status?.ca === "untrusted" ? status.ca_install_command : null);
      return;
    }
    await appStore.refresh();
    const status = appStore.getSnapshot().cursorHarness;
    setCaCommand(status?.ca === "untrusted" ? status.ca_install_command : null);
  };

  const openCaTerminal = async () => {
    const command = caCommand || appStore.getSnapshot().cursorHarness?.ca_install_command;
    if (!command) {
      await openCaDialog(true);
      return;
    }
    try {
      await api.openCursorCaInstallTerminal(command);
      setCaCommand(command);
      message(t("已打开终端，请完成证书安装后点击重新检测"), { duration: 5_000 });
    } catch (cause) {
      message(cause instanceof Error ? cause.message : String(cause), { duration: 5_000 });
    }
  };

  const refreshCa = async () => {
    await appStore.refresh();
    const status = appStore.getSnapshot().cursorHarness;
    if (status?.ca === "ready") {
      setCaCommand(null);
      message(t("CA 证书已安装并正常受信任"));
      return;
    }
    setCaCommand(status?.ca === "untrusted" ? status.ca_install_command : null);
    message(t("尚未检测到受信任的 CA 证书"), { duration: 5_000 });
  };

  const acceptAgreement = () => {
    localStorage.setItem(LEGAL_AGREEMENT_KEY, JSON.stringify({ accepted: true, version: "v1", acceptedAt: new Date().toISOString() }));
    setAgreementAccepted(true);
  };

  const rejectAgreement = () => {
    if ("__TAURI_INTERNALS__" in window) void exit(0);
    else window.close();
  };

  const actionText = busy ? t("处理中…") : authorized ? t("退出") : t("激活");

  const handleAction = async () => {
    if (authorized) await logout();
    else await activate();
  };

  const progressModifier = (quotaExceeded || usagePercent >= 95)
    ? styles.progressDanger
    : usagePercent >= 80
    ? styles.progressWarning
    : "";

  const settingsItems = [
    { title: t("Cursor 版本"), description: cursorHarness?.cursor_version ?? t("版本未知"), icon: circleInfoIcon, action: () => setDialog("cursor-version") },
    { title: t("模型测试"), description: t("选择模型并发送测试"), icon: boxesIcon, action: () => setDialog("model-test") },
    { title: t("网络检测"), description: t("DNS、代理与服务器连通性"), icon: activityIcon, action: () => setDialog("network") },
    { title: t("插件重置"), description: pluginResetting ? t("正在重新加载默认运行时") : t("清空插件配置并恢复首次安装状态"), icon: refreshCwIcon, action: () => setResetConfirmOpen(true), disabled: pluginResetting },
    { title: t("强制 HOST"), description: t("DNS 异常时强制连接服务器"), icon: providerIcon, action: () => void openHostsDialog() },
    { title: t("CA 证书"), description: t("检测并安装本地代理所需的系统证书"), icon: keyRoundIcon, action: () => void openCaDialog() },
    { title: t("用户协议和隐私政策"), description: t("查看使用条款与隐私说明"), icon: bookOpenIcon, action: () => { setLegalKey("agreement"); setDialog("legal"); } },
  ];
  const caState = cursorHarness?.ca ?? "missing";
  const caStateLabel = caState === "ready"
    ? t("已安装并正常")
    : caState === "untrusted"
    ? t("证书已生成，尚未受信任")
    : caState === "invalid"
    ? t("证书文件异常")
    : t("尚未初始化");
  const caActionLabel = caState === "ready"
    ? t("重新检测")
    : caState === "untrusted"
    ? t("安装证书")
    : t("初始化证书");
  const usageTotalPages = Math.max(1, Math.ceil(usageTotal / 10));
  const usageRange = usageTotal === 0
    ? "0 / 0"
    : `${(usagePage - 1) * 10 + 1}-${Math.min(usageTotal, usagePage * 10)} / ${usageTotal}`;

  const workbench = (
    <div className={styles.page}>
      <section className={styles.card}>
        <header className={styles.sectionHeader}>
          <div className={styles.sectionTitle}>
            <span className={styles.shieldKeyIcon}>
              <Icon icon={shieldCheckIcon} size="1.15em" />
            </span>
            <span>{t("软件授权")}</span>
            <button
              type="button"
              className={styles.bellButton}
              aria-label={t("查看今日公告")}
              title={t("今日公告")}
              onClick={() => setDialog("announcement")}
            >
              <Icon icon={bellIcon} size="1.1em" />
            </button>
          </div>
          {systemAnnouncement && (
            <button
              type="button"
              className={styles.systemAnnouncement}
              aria-label={t("查看系统公告")}
              title={systemAnnouncement}
              onClick={() => setDialog("system-announcement")}
            >
              <span className={styles.systemAnnouncementText} aria-hidden="true">{systemAnnouncement}</span>
            </button>
          )}
          <span className={[styles.statusBadge, badge.style].join(" ")}>
            <span className={styles.statusDot} />
            <span>{badge.text}</span>
          </span>
        </header>

        <div className={styles.activationRow}>
          <div ref={codeFieldRef} className={styles.codeField}>
            <input
              value={code}
              type="password"
              autoComplete="off"
              placeholder={authorized ? t("已激活，请退出后更换卡密") : t("请输入激活码")}
              onFocus={() => setHistoryOpen(history.length > 0)}
              onChange={(event) => setCode(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter") void handleAction();
                if (event.key === "Escape") setHistoryOpen(false);
              }}
            />
            <button
              type="button"
              className={styles.historyButton}
              aria-label={t("历史卡密")}
              title={t("历史卡密记录")}
              onMouseDown={(event) => event.preventDefault()}
              onClick={() => setHistoryOpen((open) => !open)}
            >
              <Icon icon={clockIcon} size="1.1em" />
            </button>
            {historyOpen && (
              <div className={styles.historyMenu}>
                <div className={styles.historyHeader}><span>{t("历史卡密记录")}</span></div>
                {history.length === 0 ? (
                  <div className={styles.emptyHistory}>{t("暂无历史卡密")}</div>
                ) : (
                  <>
                    {history.map((item) => (
                      <button
                        key={item}
                        type="button"
                        className={styles.historyItem}
                        onMouseDown={(event) => event.preventDefault()}
                        onClick={() => { setCode(item); setHistoryOpen(false); }}
                      >
                        <Icon icon={keyRoundIcon} size="1em" />
                        <span>{maskCode(item)}</span>
                      </button>
                    ))}
                    <button
                      type="button"
                      className={styles.clearHistory}
                      onMouseDown={(event) => event.preventDefault()}
                      onClick={() => { setHistory([]); persistCodeHistory([]); setHistoryOpen(false); }}
                    >
                      {t("清除所有记忆")}
                    </button>
                  </>
                )}
              </div>
            )}
          </div>
          <button
            type="button"
            className={styles.actionButton}
            disabled={busy}
            onClick={() => void handleAction()}
          >
            {actionText}
          </button>
        </div>

        <dl className={styles.detailGrid}>
          <dt className={styles.licenseCodeLabel}>
            <span>{t("激活码")}</span>
            <button
              type="button"
              className={styles.unlinkIconButton}
              aria-label={t("解绑设备")}
              title={t("解绑设备")}
              disabled={busy}
              onClick={() => setUnbindOpen(true)}
            >
              <Icon icon={unlinkIcon} size="1em" />
            </button>
          </dt>
          <dd>
            <button
              type="button"
              className={styles.codeButton}
              disabled={!license.license_code_masked}
              aria-label={t("点击复制授权标识")}
              title={t("点击复制授权标识")}
              onClick={() => void copyCode()}
            >
              <span className={styles.codeText}>{license.license_code_masked || t("未绑定")}</span>
              <Icon icon={copyIcon} size="1.05em" className={styles.copyIcon} />
            </button>
          </dd>
          <dt>{t("到期时间")}</dt>
          <dd title={expiresAt}>{expiresAt}</dd>
          <dt>{t("服务状态")}</dt>
          <dd className={serviceRunning ? styles.serviceOn : styles.serviceOff}>
            <span>{serviceRunning ? t("运行中") : t("未启动")}</span>
          </dd>
        </dl>
      </section>

      <section className={styles.card}>
        <header className={styles.sectionHeader}>
          <div className={styles.sectionTitle}>
            <span className={styles.userIcon}>
              <Icon icon={gaugeIcon} size="1.15em" />
            </span>
            <span>{t("当前用量")}</span>
          </div>
          <div className={styles.headerActions}>
            <button
              type="button"
              className={styles.iconButton}
              aria-label={t("系统设置")}
              title={t("系统设置")}
              onClick={() => setDialog("settings")}
            >
              <Icon icon={slidersHorizontalIcon} size="1.1em" />
            </button>
            <button
              type="button"
              className={styles.iconButton}
              aria-label={t("同步授权和统计")}
              title={t("刷新统计")}
              disabled={busy}
              onClick={() => void sync()}
            >
              <Icon icon={refreshCwIcon} size="1.05em" className={busy ? styles.spinning : undefined} />
            </button>
          </div>
        </header>

        <div className={styles.metrics}>
          <div className={styles.metricItem}>
            <span className={styles.metricLabel}>
              <span>{t("缓存命中")}</span>
              <Icon icon={circleInfoIcon} size="1.05em" />
            </span>
            <strong className={styles.metricValue}>{!authorized ? "0%" : cacheRate === null ? "--" : `${cacheRate.toFixed(1)}%`}</strong>
          </div>
          <div className={styles.metricItem}>
            <span className={styles.metricLabel}>
              <span>{t("对话轮次")}</span>
              <Icon icon={circleInfoIcon} size="1.05em" />
            </span>
            <strong className={styles.metricValue}>{authorized ? (turnsTotal === null ? "--" : compactNumber(turnsTotal)) : "0"}</strong>
          </div>
          <div className={styles.metricItem}>
            <span className={styles.metricLabel}>
              <span>{t("token消耗")}</span>
              <Icon icon={circleInfoIcon} size="1.05em" />
            </span>
            <strong className={styles.metricValue}>{authorized ? compactNumber(totalTokens) : "0"}</strong>
          </div>
        </div>

        <div className={styles.usageLine}>
          <strong>{formatMoney(authorized ? usedAmount : null)}</strong>
          <span> / {formatMoney(authorized ? totalAmount : null)}</span>
        </div>
        <div
          className={styles.progress}
          role="progressbar"
          aria-label={t("当前用量")}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={usagePercent}
        >
          <i
            className={[styles.progressBar, progressModifier].join(" ")}
            style={{ width: `${Math.max(2, usagePercent)}%` }}
          />
        </div>
        <div className={styles.usageFooter}>
          <span className={styles.usageRate}>
            {t("使用率")} <strong className={progressModifier}>{reportedUsagePercent === null && totalAmount === null ? "--" : `${usagePercent.toFixed(2)}%`}</strong>
          </span>
          <button type="button" className={styles.detailsLink} onClick={openUsageDetails}>
            <span>{t("查看使用详情")}</span>
            <Icon icon={chevronRightIcon} size="0.95em" />
          </button>
        </div>
      </section>

      <section className={styles.modeFeature}>
        <div className={styles.modeIconBox}>
          <Icon icon={shieldCheckIcon} size="1.3em" />
        </div>
        <div className={styles.modeText}>
          <strong>{t("免魔法模式")}</strong>
          <small>{serviceRunning ? t("本地代理服务正常运行中") : quotaExceeded ? t("额度已用完，服务不可启动") : t("激活后开启")}</small>
        </div>
        <span className={styles.modeTag}>
          {serviceRunning ? t("已开启") : t("未开启")}
        </span>
      </section>

      <section className={styles.modelFeature}>
        <div className={styles.modelIconBox}>
          <Icon icon={boxesIcon} size="1.3em" />
        </div>
        <div className={styles.modelText}>
          <strong>{configuredModels ? t("模型已加载") : t("模型未加载")}</strong>
          <small>
            {configuredModels
              ? (licensedGroups ? t("{groups} 个分组 · {count} 个模型已加载", { groups: licensedGroups, count: configuredModels }) : t("已配置 {count} 个模型", { count: configuredModels }))
              : license.activated
              ? t("模型由授权服务自动加载")
              : t("请激活解锁模型")}
          </small>
        </div>
        {configuredModels ? (
          <span className={styles.modelCheck}>
            <Icon icon={circleCheckIcon} size="1.1em" />
          </span>
        ) : (
          <span
            className={styles.modelLock}
          >
            <Icon icon={lockIcon} size="1.1em" />
          </span>
        )}
      </section>

      <div className={styles.serviceActions}>
        <button
          type="button"
          className={styles.startButton}
          disabled={cursorBusy || serviceRunning || !license.activated || quotaExceeded}
          onClick={() => void startService()}
        >
          <Icon icon={zapIcon} size="1.1em" className={cursorBusy && !serviceRunning ? styles.spinning : undefined} />
          <span>{cursorBusy && !serviceRunning ? t("启动中…") : t("启动服务")}</span>
        </button>
        <button
          type="button"
          className={[styles.stopButton, serviceRunning ? styles.stopActive : ""].join(" ")}
          disabled={cursorBusy || !serviceRunning}
          onClick={() => void stopService()}
        >
          <Icon icon={powerIcon} size="1.1em" className={cursorBusy && serviceRunning ? styles.spinning : undefined} />
          <span>{cursorBusy && serviceRunning ? t("停止中…") : t("停止服务")}</span>
        </button>
      </div>

      <footer className={styles.footer}>
        <span className={styles.versionLabel}>{t("版本号：v{version}", { version })}</span>
        <div className={styles.footerActions}>
          <button type="button" onClick={() => setDialog("after-sales")}>
            <Icon icon={headsetIcon} size="1em" />
            <span>{t("联系售后")}</span>
          </button>
          <button type="button" onClick={() => void openPurchase()}>
            <Icon icon={keyRoundIcon} size="1em" />
            <span>{t("购买卡密")}</span>
          </button>
        </div>
      </footer>
    </div>
  );

  return (
    <PageLayout className={styles.layout}>
      <VirtualPage
        sections={[{ key: "legacy-workbench", estimatedHeight: 550, content: workbench }]}
        contentClassName={styles.virtualContent}
      />

      <Modal
        open={dialog === "announcement" || dialog === "system-announcement" || dialog === "after-sales"}
        title={dialogTitle}
        compact
        initialFocus={dialog === "announcement" ? "dialog" : "first"}
        closeLabel="OK"
        secondaryAction={dialog === "system-announcement" ? undefined : (
          <button
            type="button"
            className={styles.dialogHelpButton}
            onClick={() => void openRemoteUrl(helpUrl, t("暂未配置帮助文档"))}
          >
            {t("帮助")}
          </button>
        )}
        onClose={() => setDialog(null)}
      >
        <div className={styles.dialogText}>
          {dialog === "announcement" ? announcement : dialog === "system-announcement" ? systemAnnouncement : afterSales}
        </div>
      </Modal>

      <Modal
        open={!agreementAccepted}
        title={t("用户协议和隐私政策")}
        role="alertdialog"
        compact
        fullHeight
        closeLabel={t("拒绝")}
        submitLabel={t("同意")}
        submitDisabled={!agreementChecked}
        initialFocus="submit"
        onClose={rejectAgreement}
        onSubmit={acceptAgreement}
        banner={
          <div className={styles.legalTabs}>
            <button type="button" data-active={legalKey === "agreement" || undefined} onClick={() => setLegalKey("agreement")}>{t("用户协议")}</button>
            <button type="button" data-active={legalKey === "privacy" || undefined} onClick={() => setLegalKey("privacy")}>{t("隐私政策")}</button>
          </div>
        }
        footerContent={
          <label className={styles.agreementCheck}>
            <input type="checkbox" checked={agreementChecked} onChange={(event) => setAgreementChecked(event.target.checked)} />
            <span>{t("我已阅读并同意《用户协议》和《隐私政策》")}</span>
          </label>
        }
      >
        <article className={styles.legalText}>
          <p>{legalDoc.intro}</p>
          {legalDoc.sections.map((section) => (
            <section key={section.title}>
              <strong>{section.title}</strong>
              {section.paragraphs?.map((paragraph) => <p key={paragraph}>{paragraph}</p>)}
              {section.items && <ul>{section.items.map((item) => <li key={item}>{item}</li>)}</ul>}
            </section>
          ))}
        </article>
      </Modal>

      <Modal
        open={dialog === "legal"}
        title={t("用户协议和隐私政策")}
        compact
        fullHeight
        closeLabel={t("关闭")}
        onClose={() => setDialog(null)}
        banner={
          <div className={styles.legalTabs}>
            <button type="button" data-active={legalKey === "agreement" || undefined} onClick={() => setLegalKey("agreement")}>{t("用户协议")}</button>
            <button type="button" data-active={legalKey === "privacy" || undefined} onClick={() => setLegalKey("privacy")}>{t("隐私政策")}</button>
          </div>
        }
      >
        <article className={styles.legalText}>
          <p>{legalDoc.intro}</p>
          {legalDoc.sections.map((section) => (
            <section key={section.title}>
              <strong>{section.title}</strong>
              {section.paragraphs?.map((paragraph) => <p key={paragraph}>{paragraph}</p>)}
              {section.items && <ul>{section.items.map((item) => <li key={item}>{item}</li>)}</ul>}
            </section>
          ))}
        </article>
      </Modal>

      <Modal
        open={dialog === "settings"}
        title={t("系统设置")}
        compact
        closeLabel={t("关闭")}
        onClose={() => setDialog(null)}
      >
        <DetailRetentionSetting />
        <div className={styles.settingsList}>
            {settingsItems.map((item) => (
            <button key={item.title} type="button" disabled={item.disabled} onClick={() => { setDialog(null); item.action(); }}>
              <div className={styles.settingsItemIcon}>
                <Icon icon={item.icon} size="1.25em" />
              </div>
              <span>
                <strong>{item.title}</strong>
                <small>{item.description}</small>
              </span>
              <Icon icon={chevronRightIcon} size="1.1em" className={styles.settingsArrow} />
            </button>
          ))}
        </div>
      </Modal>

      <CursorVersionDialog
        open={dialog === "cursor-version"}
        version={cursorHarness?.cursor_version ?? null}
        installPath={cursorHarness?.cursor_install_path ?? null}
        onClose={() => setDialog(null)}
      />

      <ConfirmDialog
        open={confirmRestartCursor}
        title={t("启动服务需要重启 Cursor")}
        busy={cursorBusy}
        cancelLabel={t("稍后重启")}
        confirmLabel={t("重启 Cursor 并启动服务")}
        onCancel={() => {
          setConfirmRestartCursor(false);
        }}
        onConfirm={() => void restartCursor()}
      >
        <p>{t("检测到 Cursor 当前正在运行。为了让新的代理配置生效，需要重启 Cursor。请先保存所有工作；确认后会先请求正常关闭，若 8 秒内无法关闭，将强制结束 Cursor 并重新打开；未保存的更改可能丢失。")}</p>
      </ConfirmDialog>
      <ConfirmDialog
        open={resetConfirmOpen}
        title={t("确认插件重置")}
        busy={pluginResetting}
        cancelLabel={t("取消")}
        confirmLabel={pluginResetting ? t("重置中…") : t("确认重置")}
        onCancel={() => setResetConfirmOpen(false)}
        onConfirm={() => void resetPlugins()}
      >
        <div className={styles.resetConfirm}>
          <Icon icon={triangleAlertIcon} size="1.2em" />
          <p>{t("这会停止插件进程，清空插件配置和运行时目录，并重新初始化默认运行时。")}</p>
        </div>
      </ConfirmDialog>

      <Modal
        open={resetLogOpen}
        title={t("插件重置日志")}
        compact
        busy={pluginResetting}
        closeLabel={t("关闭")}
        onClose={() => { if (!pluginResetting) setResetLogOpen(false); }}
      >
        <div className={styles.resetLog} aria-live="polite">
          {resetLog.map((entry, index) => (
            <div key={`${entry.text}-${index}`} className={styles.resetLogEntry} data-level={entry.level}>
              <span className={styles.resetLogPrefix}>[{entry.level.toUpperCase()}]</span>
              <span>{entry.text}</span>
            </div>
          ))}
        </div>
      </Modal>

      <Modal
        open={dialog === "ca"}
        title={t("CA 证书")}
        compact
        closeLabel="OK"
        submitLabel={caActionLabel}
        busy={busy || cursorBusy}
        onClose={() => setDialog(null)}
        onSubmit={() => {
          if (caState === "ready") void refreshCa();
          else if (caState === "untrusted") void openCaTerminal();
          else void openCaDialog(true);
        }}
      >
        <div className={styles.caDialog}>
          <div className={styles.caStatus} data-ready={caState === "ready" || undefined}>
            <Icon icon={caState === "ready" ? circleCheckIcon : triangleAlertIcon} size="1.2em" />
            <div>
              <strong>{caStateLabel}</strong>
              <small>{t("用于解析 Cursor HTTPS 请求的本地代理证书")}</small>
            </div>
          </div>
          <p>
            {caState === "ready"
              ? t("系统已信任 Cursor Way 本地 CA，可以启动服务并接管 Cursor 请求。")
              : caState === "untrusted"
              ? t("证书已经生成，但还没有安装到系统证书存储。点击“安装证书”打开终端，按系统提示授权后返回重新检测。")
              : t("首次运行需要生成本地 CA 证书。生成后还需要在系统中授权安装，软件不会在后台静默修改系统证书。")}
          </p>
          {caCommand && caState !== "ready" && <pre className={styles.caCommand}>{caCommand}</pre>}
        </div>
      </Modal>

      <Modal
        open={dialog === "network"}
        title={t("网络检测")}
        compact
        fullHeight
        closeLabel={t("关闭")}
        onClose={() => setDialog(null)}
      >
        <DiagnosticsPanel compact />
      </Modal>

      <Modal
        open={dialog === "model-test"}
        title={t("模型测试")}
        compact
        closeLabel={t("关闭")}
        onClose={() => setDialog(null)}
      >
        <CursorModelTestPanel models={models} />
      </Modal>

      <Modal
        open={dialog === "hosts"}
        title={t("强制 HOST")}
        compact
        busy={hostsBusy}
        closeLabel={t("关闭")}
        submitLabel={hostsStatus?.active ? t("重新强制") : t("确认强制")}
        submitDisabled={hostsStatus?.supported === false}
        secondaryAction={hostsStatus?.active ? (
          <button type="button" className={styles.dialogHelpButton} disabled={hostsBusy} onClick={() => void updateHosts("restore")}>
            {t("还原 HOST")}
          </button>
        ) : undefined}
        onClose={() => setDialog(null)}
        onSubmit={() => void updateHosts("force")}
      >
        <div className={styles.hostsDialog}>
          <p>{t("将授权服务和模型服务分别解析到各自的服务器 IP。优先使用服务器下发的独立地址；未下发时使用对应的内置备用 IP。系统将请求管理员权限并刷新 DNS 缓存。")}</p>
          <div className={styles.hostsMappings}>
            <div className={styles.hostsMappingRow}>
              <code>cursor.vei1.com</code>
              <strong>{licenseServerIp || hostsStatus?.license_server_ip || t("自动解析")}</strong>
            </div>
            <div className={styles.hostsMappingRow}>
              <code>api.xai.vin</code>
              <strong>{modelServerIp || hostsStatus?.model_server_ip || t("自动解析")}</strong>
            </div>
          </div>
          <div className={styles.hostsStatus} data-active={hostsStatus?.active || undefined}>
            {hostsStatus?.supported === false
              ? t("当前系统不支持此功能")
              : hostsStatus?.active
              ? t("强制 HOST 已启用")
              : t("强制 HOST 未启用")}
          </div>
        </div>
      </Modal>

      <Modal
        open={dialog === "usage"}
        title={t("使用详情")}
        compact
        fullHeight
        closeLabel={t("关闭")}
        onClose={() => setDialog(null)}
      >
        <div className={styles.usageDialog}>
          <div className={styles.usageDialogSummary}>
            <span>{t("当前卡密请求明细")}</span>
            <strong>{usageRange}</strong>
          </div>
          {usageError && <div className={styles.usageError}>{usageError}</div>}
          {usageLoading && usageRecords.length === 0 ? (
            <div className={styles.usageEmpty}>{t("加载中…")}</div>
          ) : usageRecords.length === 0 ? (
            <div className={styles.usageEmpty}>{t("暂无使用明细")}</div>
          ) : (
            <div className={styles.usageRecordList}>
              {usageRecords.map((record, index) => (
                <article
                  key={`${record.requestId}-${record.modelCallId}-${record.createdAt}-${index}`}
                  className={styles.usageRecord}
                >
                  <header>
                    <strong title={record.requestId || record.modelCallId || record.conversationId}>
                      {record.requestId || record.modelCallId || record.conversationId || t("请求记录")}
                    </strong>
                    <span>{formatUsageStatus(record)}</span>
                  </header>
                  <div className={styles.usageRecordMeta}>
                    {formatUsageTime(record.createdAt)} · {formatUsageKind(record.kind)} · {record.runtimeModelId || t("未知模型")}
                  </div>
                  <div className={styles.usageRecordStats}>
                    <span>{t("入")} {compactNumber(record.inputTokens)}</span>
                    <span>{t("出")} {compactNumber(record.outputTokens)}</span>
                    <span>{t("总")} {compactNumber(record.totalTokens)}</span>
                  </div>
                  <footer>
                    <span>{t("缓存")} {compactNumber(record.cacheReadTokens + record.cacheWriteTokens)}</span>
                    <span>{t("费用")} {record.totalCost.toFixed(4)}</span>
                    <span>{record.durationMs > 0 ? `${t("耗时")} ${record.durationMs}ms` : ""}</span>
                  </footer>
                </article>
              ))}
            </div>
          )}
          <div className={styles.usagePagination}>
            <button
              type="button"
              disabled={usageLoading || usagePage <= 1}
              onClick={() => void loadUsageRecords(usagePage - 1, usageSnapshotId)}
            >
              {t("上一页")}
            </button>
            <span>{usagePage} / {usageTotalPages}</span>
            <button
              type="button"
              disabled={usageLoading || usagePage >= usageTotalPages}
              onClick={() => void loadUsageRecords(usagePage + 1, usageSnapshotId)}
            >
              {t("下一页")}
            </button>
          </div>
        </div>
      </Modal>

      <ConfirmDialog
        open={unbindOpen}
        title={t("解绑设备")}
        busy={busy}
        cancelLabel={t("取消")}
        confirmLabel={busy ? t("解绑中…") : t("确认解绑")}
        onCancel={() => { setUnbindOpen(false); setUnbindCode(""); }}
        onConfirm={() => void unbind()}
      >
        <div className={styles.unbindDialog}>
          <div className={styles.unbindAlert}>
            <Icon icon={triangleAlertIcon} size="1.2em" />
            <p>{t("输入需要解绑的激活码，将解除该卡密在当前设备上的绑定。解绑成功后可在其他设备重新激活。")}</p>
          </div>
          <div className={styles.unbindField}>
            <label>{t("激活码确认")}</label>
            <input
              value={unbindCode}
              type="password"
              autoComplete="off"
              placeholder={t("请输入激活码")}
              onChange={(event) => setUnbindCode(event.target.value)}
              onKeyDown={(event) => { if (event.key === "Enter") void unbind(); }}
            />
          </div>
        </div>
      </ConfirmDialog>
    </PageLayout>
  );
}

function compactNumber(value: number) {
  if (value >= 100_000_000) return `${(value / 100_000_000).toFixed(1).replace(".0", "")}亿`;
  if (value >= 10_000) return `${(value / 10_000).toFixed(1).replace(".0", "")}万`;
  if (value >= 1_000) return `${(value / 1_000).toFixed(1).replace(".0", "")}K`;
  return String(Math.max(0, Math.round(value)));
}

function formatMoney(value: number | null) {
  return value === null ? "$--" : `$${Math.max(0, value).toFixed(2)}`;
}
