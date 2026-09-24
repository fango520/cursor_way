import { useEffect, useState } from "react";
import { api, type CursorRunModeStatus, type NetworkDiagnosticResult } from "../../shared/api";
import { Button } from "../../shared/ui/Button";
import { TitledCard } from "../../shared/ui/TitledCard";
import { useMessage } from "../../shared/ui/message";
import styles from "./DiagnosticsSettingsCard.module.scss";

/** Network checks are shared by the full settings page and the legacy home dialog. */
export function DiagnosticsPanel({ compact = false }: { compact?: boolean }) {
  const message = useMessage();
  const [network, setNetwork] = useState<NetworkDiagnosticResult | null>(null);
  const [runMode, setRunMode] = useState<CursorRunModeStatus | null>(null);
  const [busy, setBusy] = useState(false);

  const refresh = async () => {
    setBusy(true);
    try {
      const [nextNetwork, nextRunMode] = await Promise.all([
        api.networkDiagnostics(),
        api.cursorRunMode(),
      ]);
      setNetwork(nextNetwork);
      setRunMode(nextRunMode);
    } catch (cause) {
      message(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    void refresh();
  }, []);

  if (compact) {
    return <div className={styles.compactPanel}>
      <div className={styles.compactToolbar}>
        <div>
          <strong>{t("网络诊断")}</strong>
          <small>{network ? `${network.summary} · ${network.checkedAt}` : t("尚未运行网络检测")}</small>
        </div>
        <Button size="small" disabled={busy} onClick={() => void refresh()}>{busy ? t("检测中…") : t("重新检测")}</Button>
      </div>
      {network && <div className={styles.compactList}>
        {network.items.map((item) => <div className={styles.compactItem} key={item.key} data-status={item.status}>
          <span className={styles.statusDot} />
          <div className={styles.compactItemContent}>
            <div className={styles.compactItemHeader}>
              <strong>{item.title}</strong>
              <span>{item.durationMs != null ? item.durationMs + " ms" : item.status}</span>
            </div>
            <p>{item.detail}</p>
            {item.suggestion && <small>{item.suggestion}</small>}
          </div>
        </div>)}
      </div>}
      <div className={styles.compactRunMode} data-status={runMode?.needs_run_everything ? "warning" : "success"}>
        <span className={styles.statusDot} />
        <div>
          <strong>{!runMode ? t("正在读取 Cursor 状态") : runMode.run_everything ? t("Run Everything 已启用") : t("当前不是 Run Everything")}</strong>
          {runMode && <small>{runMode.warning || (runMode.detected ? t("检测来源") + "：" + runMode.source : t("尚未检测到明确的 Cursor 运行模式"))}</small>}
          {runMode?.recent_sandbox_unsupported_error && <small>{t("最近日志出现 Sandbox 不支持错误，Windows 下建议启用 Run Everything。")}</small>}
          {runMode?.needs_run_everything && <small>{t("打开 Cursor Settings → Agents，将 Run Mode 设置为 Run Everything，然后回到这里重新检测。")}</small>}
        </div>
      </div>
    </div>;
  }

  return <div className={styles.panel}>
    <TitledCard title={t("网络诊断")} action={<Button size="small" disabled={busy} onClick={() => void refresh()}>{busy ? t("检测中…") : t("重新检测")}</Button>}>
      {!network ? <div className={styles.empty}>{t("尚未运行网络检测")}</div> : <div className={styles.diagnostics}>
        <div className={styles.summary} data-status={network.overallStatus}>
          <strong>{network.summary}</strong>
          <small>{network.checkedAt}</small>
        </div>
        {network.items.map((item) => <div className={styles.item} key={item.key} data-status={item.status}>
          <div className={styles.itemHeader}><strong>{item.title}</strong><span>{item.durationMs != null ? item.durationMs + " ms" : item.status}</span></div>
          <div>{item.detail}</div>
          {item.suggestion && <small>{item.suggestion}</small>}
        </div>)}
      </div>}
    </TitledCard>
    <TitledCard title={t("Cursor Agent 运行模式")}>
      {!runMode ? <div className={styles.empty}>{t("正在读取 Cursor 状态")}</div> : <div className={styles.runMode}>
        <div className={styles.summary} data-status={runMode.needs_run_everything ? "warning" : "success"}>
          <strong>{runMode.run_everything ? t("Run Everything 已启用") : t("当前不是 Run Everything")}</strong>
          <small>{runMode.detected ? t("检测来源") + "：" + runMode.source : t("尚未检测到明确的 Cursor 运行模式")}</small>
        </div>
        {runMode.warning && <div className={styles.warning}>{runMode.warning}</div>}
        {runMode.recent_sandbox_unsupported_error && <div className={styles.warning}>{t("最近日志出现 Sandbox 不支持错误，Windows 下建议启用 Run Everything。")}</div>}
        <div className={styles.guide}>
          <strong>{t("设置方法")}</strong>
          <span>{t("打开 Cursor Settings → Agents，将 Run Mode 设置为 Run Everything，然后回到这里重新检测。")}</span>
        </div>
      </div>}
    </TitledCard>
  </div>;
}
