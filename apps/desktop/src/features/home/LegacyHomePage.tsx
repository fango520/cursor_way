import { useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import { exit } from "@tauri-apps/plugin-process";
import { api, type LicenseStatus } from "../../shared/api";
import { currentAppVersion } from "../../shared/native/appLifecycle";
import { appStore, useAppStore } from "../../shared/store/appStore";
import { PageLayout } from "../../shell/layout/PageLayout";
import { VirtualPage } from "../../shell/layout/VirtualPage";
import { ConfirmDialog } from "../../shared/ui/ConfirmDialog";
import { Icon } from "../../shared/ui/Icon";
import { Modal } from "../../shared/ui/Modal";
import { useMessage } from "../../shared/ui/message";
import {
  checkIcon,
  flatColorAreaChartIcon,
  flatColorDataConfigurationIcon,
  flatColorSettingsIcon,
  informationOutlineIcon,
  refreshIcon,
  settingsIcon,
} from "../../shared/ui/icons";
import styles from "./LegacyHomePage.module.scss";

type DialogKind = "announcement" | "after-sales" | "legal" | "settings" | null;
type LegalKey = "agreement" | "privacy";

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

function statusText(license: LicenseStatus) {
  if (license.status === "quota_exceeded") return t("额度已用完");
  if (license.activated) return t("已激活");
  if (license.status === "expired") return t("已过期");
  if (license.status && license.status !== "inactive") return t("授权失效");
  return t("未授权");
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
  const { license, overview, cursorHarness, cursorBusy } = useAppStore();
  const navigate = useNavigate();
  const message = useMessage();
  const [code, setCode] = useState("");
  const [history, setHistory] = useState(readCodeHistory);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [dialog, setDialog] = useState<DialogKind>(null);
  const [legalKey, setLegalKey] = useState<LegalKey>("agreement");
  const [unbindOpen, setUnbindOpen] = useState(false);
  const [unbindCode, setUnbindCode] = useState("");
  const [version, setVersion] = useState("2.0.1");
  const [agreementAccepted, setAgreementAccepted] = useState(hasAcceptedLegalAgreement);
  const [agreementChecked, setAgreementChecked] = useState(false);

  useEffect(() => {
    void appStore.refresh();
    void currentAppVersion().then(setVersion).catch(() => undefined);
  }, []);

  useEffect(() => {
    if (!license.activated) return;
    const delay = Math.max(60, license.poll_interval_seconds || 60) * 1000;
    const timer = window.setInterval(() => {
      void api.syncLicense().then(appStore.setLicense).catch(() => undefined);
    }, delay);
    return () => window.clearInterval(timer);
  }, [license.activated, license.poll_interval_seconds]);

  const remoteData = license.data ?? {};
  const active = license.activated;
  const quotaExceeded = license.status === "quota_exceeded";
  const authorized = active || quotaExceeded;
  const announcement = dataText(remoteData, "announcement", "content") || t("暂无公告");
  const announcementTitle = dataText(remoteData, "notice_title", "announcement_title", "title") || t("今日公告");
  const afterSales = dataText(remoteData, "after_sale_detail", "afterSales", "after_sale") || t("暂未配置售后联系方式");
  const expiresAt = dataText(remoteData, "expires_at", "expiresAt", "license_expires_at") || license.access_token_expires_at || "-";
  const serviceRunning = cursorHarness?.integration === "enabled" && cursorHarness.settings_applied;
  const licensedGroups = Array.isArray(remoteData.model_groups) ? remoteData.model_groups.length : 0;
  const configuredModels = licensedModelCount(remoteData) || cursorHarness?.configured_models || 0;
  const totalTokens = overview.metrics.token_usage;
  const cacheTotal = overview.metrics.cache_read_tokens + overview.metrics.cache_write_tokens;
  const cacheRate = overview.metrics.prompt_tokens > 0 ? Math.min(100, cacheTotal / overview.metrics.prompt_tokens * 100) : null;
  const totalAmount = dataNumber(remoteData, "total_amount", "totalAmount");
  const usedAmount = dataNumber(remoteData, "used_amount", "usedAmount");
  const remainingAmount = dataNumber(remoteData, "remaining_amount", "remainingAmount");
  const reportedUsagePercent = dataNumber(remoteData, "usage_percent", "usagePercent");
  const usagePercent = Math.min(100, Math.max(0, reportedUsagePercent ?? (totalAmount && usedAmount !== null ? usedAmount / totalAmount * 100 : 0)));
  const document = legalDocument(legalKey);
  const dialogTitle = dialog === "announcement" ? announcementTitle : dialog === "after-sales" ? t("联系售后") : "";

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

  const runLicense = async (action: () => Promise<LicenseStatus>, success: string, stopService = false) => {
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
      await appStore.refresh();
      message(success);
      return true;
    } catch (cause) {
      message(cause instanceof Error ? cause.message : String(cause), { duration: 5_000 });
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
    if (await runLicense(() => api.activateLicense(value), t("激活成功"))) {
      setCode("");
    }
  };

  const logout = async () => {
    if (await runLicense(() => api.logoutLicense(), t("已退出授权"), true)) setCode("");
  };

  const sync = async () => {
    await runLicense(() => api.syncLicense(), t("授权状态已同步"));
  };

  const unbind = async () => {
    const value = unbindCode.trim();
    if (!value) { message(t("请输入激活码")); return; }
    if (await runLicense(() => api.unbindLicense(value), t("设备已解绑，请重新激活"), true)) {
      setUnbindCode("");
      setUnbindOpen(false);
    }
  };

  const toggleService = async () => {
    const next = await appStore.setCursorEnabled(!serviceRunning);
    if (!next) {
      message(appStore.getSnapshot().error || t("服务状态更新失败"), { duration: 5_000 });
      return;
    }
    message(next.settings_applied ? t("服务已启动") : t("服务已停止"));
  };

  const copyCode = async () => {
    if (!license.license_code_masked) return;
    try {
      await api.copyCursorText(license.license_code_masked);
      message(t("授权标识已复制"));
    } catch (cause) {
      message(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const showContactMessage = (text: string) => message(text);

  const acceptAgreement = () => {
    localStorage.setItem(LEGAL_AGREEMENT_KEY, JSON.stringify({ accepted: true, version: "v1", acceptedAt: new Date().toISOString() }));
    setAgreementAccepted(true);
  };

  const rejectAgreement = () => {
    if ("__TAURI_INTERNALS__" in window) void exit(0);
    else window.close();
  };

  const settingsItems = [
    { title: t("模型配置"), description: t("管理本地模型和 Cursor 接管"), icon: flatColorDataConfigurationIcon, action: () => navigate("/harness/cursor") },
    { title: t("系统设置"), description: t("网络检测、TAB、导入导出和高级设置"), icon: flatColorSettingsIcon, action: () => navigate("/settings") },
    { title: t("使用说明"), description: t("查看用户协议、隐私政策和帮助文档"), icon: flatColorAreaChartIcon, action: () => { setDialog("legal"); setLegalKey("agreement"); } },
  ];

  const workbench = <div className={styles.page}>
      <section className={styles.card}>
        <header className={styles.sectionHeader}>
          <div className={styles.sectionTitle}><span className={styles.purpleDot} /><span>{t("软件授权")}</span></div>
          <button type="button" className={styles.iconButton} aria-label={t("查看今日公告")} title={t("今日公告")} onClick={() => setDialog("announcement")}><Icon icon={informationOutlineIcon} /></button>
          <span className={[styles.status, active ? styles.active : quotaExceeded ? styles.warning : styles.inactive].join(" ")}><i />{statusText(license)}</span>
        </header>

        <div className={styles.activationRow}>
          <div className={styles.codeField}>
            <input value={code} type="password" autoComplete="off" placeholder={authorized ? t("可输入新激活码切换授权") : t("请输入激活码")} onFocus={() => setHistoryOpen(history.length > 0)} onChange={(event) => setCode(event.target.value)} onKeyDown={(event) => { if (event.key === "Enter") void (authorized ? logout() : activate()); if (event.key === "Escape") setHistoryOpen(false); }} />
            <button type="button" className={styles.historyButton} aria-label={t("历史卡密")} title={t("历史卡密")} disabled={!history.length} onMouseDown={(event) => event.preventDefault()} onClick={() => setHistoryOpen((open) => !open)}>{t("历史")}</button>
            {historyOpen && <div className={styles.historyMenu}>
              {history.map((item) => <button key={item} type="button" onMouseDown={(event) => event.preventDefault()} onClick={() => { setCode(item); setHistoryOpen(false); }}>{maskCode(item)}</button>)}
              <button type="button" className={styles.clearHistory} onMouseDown={(event) => event.preventDefault()} onClick={() => { setHistory([]); persistCodeHistory([]); setHistoryOpen(false); }}>{t("清除所有记忆")}</button>
            </div>}
          </div>
          <button type="button" className={[styles.actionButton, authorized ? styles.warningButton : styles.primaryButton].join(" ")} disabled={busy} onClick={() => void (authorized ? logout() : activate())}>{busy ? t("处理中…") : authorized ? t("退出") : t("激活")}</button>
        </div>

        <dl className={styles.detailGrid}>
          <dt>{t("激活码")}</dt><dd><button type="button" disabled={!license.license_code_masked} title={t("复制授权标识")} onClick={() => void copyCode()}>{license.license_code_masked || t("未绑定")}</button><button type="button" className={styles.unlinkButton} aria-label={t("解绑设备")} title={t("解绑设备")} disabled={busy} onClick={() => setUnbindOpen(true)}>{t("解绑")}</button></dd>
          <dt>{t("到期时间")}</dt><dd>{expiresAt}</dd>
          <dt>{t("服务状态")}</dt><dd className={serviceRunning ? styles.serviceOn : ""}>{serviceRunning ? t("运行中") : t("未启动")}</dd>
        </dl>
      </section>

      <section className={styles.card}>
        <header className={styles.sectionHeader}>
          <div className={styles.sectionTitle}><span className={styles.greenDot} /><span>{t("当前用量")}</span></div>
          <div className={styles.headerActions}>
            <button type="button" className={styles.iconButton} aria-label={t("系统设置")} title={t("系统设置")} onClick={() => setDialog("settings")}><Icon icon={settingsIcon} /></button>
            <button type="button" className={styles.iconButton} aria-label={t("同步授权和统计")} title={t("刷新统计")} disabled={busy} onClick={() => void sync()}><Icon icon={refreshIcon} className={busy ? styles.spinning : undefined} /></button>
          </div>
        </header>
        <div className={styles.metrics}>
          <Metric label={t("缓存命中")} value={cacheRate === null ? "--" : `${cacheRate.toFixed(2)}%`} />
          <Metric label={t("对话轮次")} value={String(overview.metrics.llm_calls)} />
          <Metric label={t("token消耗")} value={compactNumber(totalTokens)} />
        </div>
        <div className={styles.usageLine}><strong>{formatMoney(usedAmount)} / {formatMoney(totalAmount)}</strong><span>{t("已使用 / 总额度")}</span></div>
        <div className={styles.progress}><i style={{ width: `${usagePercent}%` }} /></div>
        <div className={styles.usageFooter}><span>{t("使用率")} <b>{reportedUsagePercent === null && totalAmount === null ? "--" : `${usagePercent.toFixed(2)}%`}</b>{remainingAmount !== null && <small>{t("剩余 {amount}", { amount: formatMoney(remainingAmount) })}</small>}</span><button type="button" onClick={() => navigate("/calls")}>{t("查看使用详情")}</button></div>
      </section>

      <section className={[styles.feature, styles.modeFeature].join(" ")}>
        <div className={styles.featureIcon}>S</div><div><strong>{t("免魔法模式")}</strong><small>{serviceRunning ? t("本地服务正在运行") : quotaExceeded ? t("额度已用完，服务不可启动") : t("激活后开启")}</small></div><span>{serviceRunning ? t("已开启") : t("未开启")}</span>
      </section>
      <section className={[styles.feature, styles.modelFeature].join(" ")}>
        <div className={styles.featureIcon}>M</div><div><strong>{configuredModels ? t("模型已加载") : t("模型未加载")}</strong><small>{configuredModels ? licensedGroups ? t("{groups} 个分组 · {count} 个模型已加载", { groups: licensedGroups, count: configuredModels }) : t("已配置 {count} 个模型", { count: configuredModels }) : t("请在模型配置中添加模型")}</small></div><Icon icon={configuredModels ? checkIcon : informationOutlineIcon} />
      </section>

      <div className={styles.serviceActions}>
        <button type="button" className={styles.startButton} disabled={cursorBusy || serviceRunning || !license.activated} onClick={() => void toggleService()}>{t("启动服务")}</button>
        <button type="button" className={styles.stopButton} disabled={cursorBusy || !serviceRunning} onClick={() => void toggleService()}>{t("停止服务")}</button>
      </div>

      <footer className={styles.footer}><span>{t("版本号：v{version}", { version })}</span><div><button type="button" onClick={() => setDialog("after-sales")}>{t("联系售后")}</button><button type="button" onClick={() => showContactMessage(t("购买卡密请通过售后入口联系"))}>{t("购买卡密")}</button></div></footer>
    </div>;

  return <PageLayout className={styles.layout}>
    <VirtualPage sections={[{ key: "legacy-workbench", estimatedHeight: 680, content: workbench }]} contentClassName={styles.virtualContent} />

    <Modal open={dialog === "announcement" || dialog === "after-sales"} title={dialogTitle} compact onClose={() => setDialog(null)}>
      <div className={styles.dialogText}>{dialog === "announcement" ? announcement : afterSales}</div>
      {dialog === "announcement" && <button type="button" className={styles.helpButton} onClick={() => showContactMessage(t("帮助文档请通过售后入口获取"))}>{t("帮助文档")}</button>}
    </Modal>

    <Modal open={!agreementAccepted} title={t("用户协议和隐私政策")} role="alertdialog" compact fullHeight closeLabel={t("拒绝")} submitLabel={t("同意")} submitDisabled={!agreementChecked} initialFocus="submit" onClose={rejectAgreement} onSubmit={acceptAgreement} footerContent={<label className={styles.agreementCheck}><input type="checkbox" checked={agreementChecked} onChange={(event) => setAgreementChecked(event.target.checked)} /><span>{t("我已阅读并同意《用户协议》和《隐私政策》")}</span></label>}>
      <div className={styles.legalTabs}><button type="button" data-active={legalKey === "agreement" || undefined} onClick={() => setLegalKey("agreement")}>{t("用户协议")}</button><button type="button" data-active={legalKey === "privacy" || undefined} onClick={() => setLegalKey("privacy")}>{t("隐私政策")}</button></div>
      <article className={styles.legalText}><p>{document.intro}</p>{document.sections.map((section) => <section key={section.title}><strong>{section.title}</strong>{section.paragraphs?.map((paragraph) => <p key={paragraph}>{paragraph}</p>)}{section.items && <ul>{section.items.map((item) => <li key={item}>{item}</li>)}</ul>}</section>)}</article>
    </Modal>

    <Modal open={dialog === "legal"} title={t("用户协议和隐私政策")} compact fullHeight onClose={() => setDialog(null)}>
      <div className={styles.legalTabs}><button type="button" data-active={legalKey === "agreement" || undefined} onClick={() => setLegalKey("agreement")}>{t("用户协议")}</button><button type="button" data-active={legalKey === "privacy" || undefined} onClick={() => setLegalKey("privacy")}>{t("隐私政策")}</button></div>
      <article className={styles.legalText}><p>{document.intro}</p>{document.sections.map((section) => <section key={section.title}><strong>{section.title}</strong>{section.paragraphs?.map((paragraph) => <p key={paragraph}>{paragraph}</p>)}{section.items && <ul>{section.items.map((item) => <li key={item}>{item}</li>)}</ul>}</section>)}</article>
    </Modal>

    <Modal open={dialog === "settings"} title={t("系统设置")} compact onClose={() => setDialog(null)}>
      <div className={styles.settingsList}>{settingsItems.map((item) => <button key={item.title} type="button" onClick={() => { setDialog(null); item.action(); }}><Icon icon={item.icon} size="1.5em" /><span><strong>{item.title}</strong><small>{item.description}</small></span><b>›</b></button>)}</div>
    </Modal>

    <ConfirmDialog open={unbindOpen} title={t("解绑设备")} busy={busy} cancelLabel={t("取消")} confirmLabel={t("确认解绑")} onCancel={() => { setUnbindOpen(false); setUnbindCode(""); }} onConfirm={() => void unbind()}>
      <div className={styles.unbindDialog}><p>{t("输入需要解绑的激活码，将解除该卡密在当前设备上的绑定。解绑成功后可重新激活。")}</p><input value={unbindCode} type="password" autoComplete="off" placeholder={t("请输入激活码")} onChange={(event) => setUnbindCode(event.target.value)} onKeyDown={(event) => { if (event.key === "Enter") void unbind(); }} /></div>
    </ConfirmDialog>
  </PageLayout>;
}

function Metric({ label, value }: { label: string; value: string }) {
  return <div><span>{label}</span><strong>{value}</strong></div>;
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
