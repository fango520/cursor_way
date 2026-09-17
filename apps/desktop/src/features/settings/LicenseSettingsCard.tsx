import { useEffect, useState } from "react";
import { api, type LicenseStatus } from "../../shared/api";
import { appStore, useAppStore } from "../../shared/store/appStore";
import { Button } from "../../shared/ui/Button";
import { FormField, SecretTextInput } from "../../shared/ui/FormControls";
import { TitledCard } from "../../shared/ui/TitledCard";
import { useMessage } from "../../shared/ui/message";
import styles from "./LicenseSettingsCard.module.scss";

function statusLabel(status: LicenseStatus) {
  if (status.activated) return t("已授权");
  if (status.status === "expired") return t("已过期");
  return t("未激活");
}

export function LicenseSettingsCard() {
  const { license } = useAppStore();
  const message = useMessage();
  const [code, setCode] = useState("");
  const [unbindCode, setUnbindCode] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => { void appStore.refreshLicense(); }, []);

  const run = async (action: () => Promise<LicenseStatus>) => {
    setBusy(true);
    try {
      const next = await action();
      appStore.setLicense(next);
      if (next.activated) { setCode(""); setUnbindCode(""); }
      message(next.activated ? t("授权状态已更新") : t("已退出授权"));
    } catch (cause) {
      message(cause instanceof Error ? cause.message : String(cause));
    } finally { setBusy(false); }
  };

  return <TitledCard title={t("远程授权")}>
    <div className={styles.body}>
      <div className={styles.statusRow}>
        <div><strong>{statusLabel(license)}</strong><small>{license.license_code_masked || t("尚未绑定激活码")}</small></div>
        <Button size="small" disabled={busy || !license.activated} onClick={() => void run(() => api.syncLicense())}>{busy ? t("处理中…") : t("同步")}</Button>
      </div>
      {!license.activated ? <div className={styles.activateRow}>
        <FormField label={t("激活码")} hint={t("激活码只会发送到授权服务器，不会保存到界面或日志。")}>
          <SecretTextInput value={code} autoComplete="off" placeholder={t("输入激活码")} onChange={(event) => setCode(event.target.value)} />
        </FormField>
        <Button variant="primary" disabled={busy || !code.trim()} onClick={() => void run(() => api.activateLicense(code.trim()))}>{busy ? t("激活中…") : t("激活")}</Button>
      </div> : <>
        <FormField label={t("解绑激活码")} hint={t("解绑设备需要再次输入当前激活码。")}>
          <SecretTextInput value={unbindCode} autoComplete="off" placeholder={t("输入当前激活码")} onChange={(event) => setUnbindCode(event.target.value)} />
        </FormField>
        <div className={styles.actions}>
        <Button size="small" disabled={busy} onClick={() => void run(() => api.logoutLicense())}>{t("退出授权")}</Button>
        <Button size="small" disabled={busy || !unbindCode.trim()} onClick={() => void run(() => api.unbindLicense(unbindCode.trim()))}>{t("解绑设备")}</Button>
        </div>
      </>}
      {license.access_token_expires_at && <small className={styles.meta}>{t("访问令牌有效期至 {date}", { date: license.access_token_expires_at })}</small>}
    </div>
  </TitledCard>;
}
