import { appStore, useAppStore } from "../../shared/store/appStore";
import { Select } from "../../shared/ui/Select";
import styles from "./SettingsPage.module.scss";

export function DetailRetentionSetting() {
  const { observability } = useAppStore();
  const label = t("自动清理调用明细");
  return (
    <div className={styles.retentionRow}>
      <div>
        <strong>{label}</strong>
        <small>{t("定期清理已完成调用中超期的请求和响应明细，保留统计数据和会话。")}</small>
      </div>
      <div className={styles.selectControl}>
        <Select
          value={String(observability?.detail_retention_days ?? 0)}
          disabled={!observability}
          ariaLabel={label}
          options={[
            { value: "0", label: t("关闭（默认）") },
            ...[7, 30, 90].map((days) => ({ value: String(days), label: t("保留 {days} 天", { days }) })),
          ]}
          onChange={(value) => void appStore.updateObservability({ detail_retention_days: Number(value) })}
        />
      </div>
    </div>
  );
}
