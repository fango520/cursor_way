import { useEffect, useRef, useState } from "react";
import {
  api,
  type CursorRunModeStatus,
  type NetworkDiagnosticEvent,
  type NetworkDiagnosticResult,
} from "../../shared/api";
import { Button } from "../../shared/ui/Button";
import { TitledCard } from "../../shared/ui/TitledCard";
import { useMessage } from "../../shared/ui/message";
import styles from "./DiagnosticsSettingsCard.module.scss";

/** Network and Cursor communication diagnostics shared across settings surfaces. */
export function DiagnosticsPanel({ compact = false }: { compact?: boolean }) {
  const message = useMessage();
  const [network, setNetwork] = useState<NetworkDiagnosticResult | null>(null);
  const [liveItems, setLiveItems] = useState<NetworkDiagnosticResult["items"]>([]);
  const [progress, setProgress] = useState<Extract<NetworkDiagnosticEvent, { type: "progress" }> | null>(null);
  const [runMode, setRunMode] = useState<CursorRunModeStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const activeController = useRef<AbortController | null>(null);

  const refresh = async () => {
    activeController.current?.abort();
    const controller = new AbortController();
    activeController.current = controller;
    setBusy(true);
    setLiveItems([]);
    setProgress(null);
    try {
      const [nextNetwork, nextRunMode] = await Promise.all([
        api.networkDiagnostics((event) => {
          if (event.type === "progress") {
            setProgress(event);
          } else if (event.type === "item") {
            setLiveItems((items) => [...items.filter((item) => item.key !== event.item.key), event.item]);
          }
        }, controller.signal),
        api.cursorRunMode(),
      ]);
      if (controller.signal.aborted) return;
      setNetwork(nextNetwork);
      setRunMode(nextRunMode);
    } catch (cause) {
      if (!controller.signal.aborted) {
        message(cause instanceof Error ? cause.message : String(cause));
      }
    } finally {
      if (activeController.current === controller) {
        activeController.current = null;
        setBusy(false);
        setProgress(null);
      }
    }
  };

  useEffect(() => {
    void refresh();
    return () => {
      activeController.current?.abort();
      activeController.current = null;
    };
  }, []);

  const progressLabel = progress
    ? `${t("检测中…")} ${progress.title} (${Math.min(progress.completed + 1, progress.total)}/${progress.total})`
    : t("检测中…");
  const displayedItems = busy ? liveItems : network?.items ?? [];

  if (compact) {
    return <div className={styles.compactPanel}>
      <div className={styles.compactToolbar}>
        <div>
          <strong>{t("网络诊断")}</strong>
          <small aria-live="polite">{busy ? progressLabel : network ? `${network.summary} · ${network.checkedAt}` : t("尚未运行网络检测")}</small>
        </div>
        <Button size="small" disabled={busy} onClick={() => void refresh()}>{busy ? t("检测中…") : t("重新检测")}</Button>
      </div>
      {busy && <progress className={styles.progressBar} max={progress?.total ?? 6} value={progress?.completed ?? 0} />}
      {(network || busy) && <div className={styles.compactList}>
        {displayedItems.map((item) => <div className={styles.compactItem} key={item.key} data-status={item.status}>
          <span className={styles.statusDot} />
          <div className={styles.compactItemContent}>
            <div className={styles.compactItemHeader}>
              <strong>{item.title}</strong>
              <span>{item.durationMs != null ? item.durationMs + " ms" : statusLabel(item.status)}</span>
            </div>
            <p>{item.detail}</p>
            {item.suggestion && <small>{item.suggestion}</small>}
            <DiagnosticSteps steps={item.steps} compact />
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
      {!network && !busy ? <div className={styles.empty}>{t("尚未运行网络检测")}</div> : <div className={styles.diagnostics}>
        <div className={styles.summary} data-status={busy ? "info" : network?.overallStatus}>
          <strong aria-live="polite">{busy ? progressLabel : network?.summary}</strong>
          <small>{busy ? `${progress?.completed ?? 0}/${progress?.total ?? 6}` : network?.checkedAt}</small>
        </div>
        {busy && <progress className={styles.progressBar} max={progress?.total ?? 6} value={progress?.completed ?? 0} />}
        {displayedItems.map((item) => <div className={styles.item} key={item.key} data-status={item.status}>
          <div className={styles.itemHeader}><strong>{item.title}</strong><span>{item.durationMs != null ? item.durationMs + " ms" : statusLabel(item.status)}</span></div>
          <div>{item.detail}</div>
          {item.suggestion && <small>{item.suggestion}</small>}
          <DiagnosticSteps steps={item.steps} />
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

function DiagnosticSteps({
  steps,
  compact = false,
}: {
  steps?: NetworkDiagnosticResult["items"][number]["steps"];
  compact?: boolean;
}) {
  if (!steps?.length) return null;
  return <div className={compact ? styles.compactSteps : styles.steps}>
    {steps.map((step) => <div className={styles.step} key={step.title} data-status={step.status}>
      <span className={styles.statusDot} />
      <div><strong>{step.title}</strong><span>{step.detail}</span></div>
    </div>)}
  </div>;
}

function statusLabel(status: NetworkDiagnosticResult["overallStatus"]): string {
  switch (status) {
    case "success": return t("正常");
    case "warning": return t("需检查");
    case "error": return t("异常");
    case "info": return t("待验证");
  }
}
