import { api } from "../../shared/api";
import { Button } from "../../shared/ui/Button";
import { Modal } from "../../shared/ui/Modal";
import { useMessage } from "../../shared/ui/message";
import styles from "./CursorVersionDialog.module.scss";

const OLD_VERSIONS_URL = "https://cursorhistory.com/versions";

export function CursorVersionDialog({
  open,
  version,
  installPath,
  onClose,
}: {
  open: boolean;
  version: string | null;
  installPath: string | null;
  onClose: () => void;
}) {
  const message = useMessage();

  const openOldVersions = async () => {
    try {
      await api.openExternalUrl(OLD_VERSIONS_URL);
    } catch (cause) {
      message(cause instanceof Error ? cause.message : String(cause), { duration: 5_000 });
    }
  };

  return (
    <Modal
      open={open}
      title={t("Cursor 安装信息")}
      closeLabel={t("关闭")}
      onClose={onClose}
      secondaryAction={
        <Button size="small" onClick={() => void openOldVersions()}>
          {t("下载旧版 Cursor")}
        </Button>
      }
    >
      <dl className={styles.details}>
        <div>
          <dt>{t("版本号")}</dt>
          <dd>{version ?? t("无法读取")}</dd>
        </div>
        <div>
          <dt>{t("安装路径")}</dt>
          <dd className={styles.path}>{installPath ?? t("未检测到安装路径")}</dd>
        </div>
      </dl>
    </Modal>
  );
}
