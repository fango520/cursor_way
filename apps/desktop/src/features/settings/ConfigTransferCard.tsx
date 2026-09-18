import { useState } from "react";
import { api } from "../../shared/api";
import { Button } from "../../shared/ui/Button";
import { ConfirmDialog } from "../../shared/ui/ConfirmDialog";
import { TitledCard } from "../../shared/ui/TitledCard";
import { useMessage } from "../../shared/ui/message";
import styles from "./ConfigTransferCard.module.scss";

export function ConfigTransferCard() {
  const message = useMessage();
  const [busy, setBusy] = useState<"export" | "import" | null>(null);
  const [pendingImportPath, setPendingImportPath] = useState<string | null>(null);

  const exportConfig = async () => {
    try {
      const path = await api.pickConfigFileSave();
      if (!path) return;
      setBusy("export");
      const result = await api.exportConfig(path);
      message(t("配置已导出：{path}", { path: result.path }));
    } catch (cause) {
      message(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(null);
    }
  };

  const chooseImport = async () => {
    try {
      const path = await api.pickConfigFileOpen();
      if (!path) return;
      setPendingImportPath(path);
    } catch (cause) {
      message(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const importConfig = async () => {
    if (!pendingImportPath) return;
    try {
      setBusy("import");
      const result = await api.importConfig(pendingImportPath);
      setPendingImportPath(null);
      message(t("配置已导入：{count} 个模型；重启软件后端口设置生效", { count: result.models }));
      window.setTimeout(() => window.location.reload(), 300);
    } catch (cause) {
      message(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(null);
    }
  };

  return <TitledCard title={t("本地配置")}>
    <div className={styles.content}>
      <div>
        <strong>{t("导出或导入完整配置")}</strong>
        <small>{t("包含模型、代理、端口、提交信息和定价设置。API Key 会写入导出文件，请妥善保管。")}</small>
      </div>
      <div className={styles.actions}>
        <Button size="small" disabled={busy !== null} onClick={() => void chooseImport()}>{t("导入配置")}</Button>
        <Button variant="primary" size="small" disabled={busy !== null} onClick={() => void exportConfig()}>{busy === "export" ? t("导出中…") : t("导出配置")}</Button>
      </div>
    </div>
    <ConfirmDialog
      open={pendingImportPath !== null}
      title={t("确认导入完整配置")}
      busy={busy === "import"}
      cancelLabel={t("取消")}
      confirmLabel={busy === "import" ? t("导入中…") : t("确认导入")}
      onCancel={() => { if (busy === null) setPendingImportPath(null); }}
      onConfirm={() => void importConfig()}
    >
      <p>{t("导入会覆盖当前模型、代理、端口、提交信息、定价和观测设置；API Key 也会被替换。此操作无法撤销。")}</p>
      {pendingImportPath && <small>{pendingImportPath}</small>}
    </ConfirmDialog>
  </TitledCard>;
}
