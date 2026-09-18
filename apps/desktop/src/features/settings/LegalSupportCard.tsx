import { useMemo, useState } from "react";
import { api } from "../../shared/api";
import { useAppStore } from "../../shared/store/appStore";
import { Button } from "../../shared/ui/Button";
import { Modal } from "../../shared/ui/Modal";
import { TitledCard } from "../../shared/ui/TitledCard";
import { useMessage } from "../../shared/ui/message";
import styles from "./LegalSupportCard.module.scss";

type DocumentKey = "agreement" | "privacy" | "notice" | "afterSales";

const documents: Record<Exclude<DocumentKey, "notice" | "afterSales">, { title: string; intro: string; sections: Array<{ title: string; paragraphs?: string[]; items?: string[] }> }> = {
  agreement: {
    title: "用户协议",
    intro: "在您开始使用本软件前，请先阅读并同意以下条款。",
    sections: [
      { title: "1. 服务说明", paragraphs: ["本软件用于提供授权、服务连接、使用统计、设备管理和相关辅助功能，实际可用功能以当前版本和服务器配置为准。", "软件可能因版本更新、网络状态、第三方服务变更或服务器策略调整而发生功能变化、中断或停止。"] },
      { title: "2. 使用规范", items: ["您应保证提交的激活码、设备信息和其他资料真实、合法、有效。", "您不得逆向、破解、篡改、绕过授权校验或干扰软件正常运行。", "您不得利用本软件从事违法违规或侵害他人权益的行为。"] },
      { title: "3. 授权与设备", paragraphs: ["授权、设备绑定、设备解绑和使用次数等数据可能与服务端同步，用于身份识别、风控控制和售后支持。"] },
      { title: "4. 风险与免责", items: ["软件按现有状态提供，不对持续可用、无错误、无中断作出绝对保证。", "您应自行判断并承担使用软件及其输出结果的业务风险。"] },
    ],
  },
  privacy: {
    title: "隐私政策",
    intro: "我们重视您的隐私，并会在必要范围内收集和使用信息。",
    sections: [
      { title: "1. 可能收集的信息", items: ["激活码、授权状态、设备解绑状态、软件版本和服务状态。", "设备标识、运行环境、错误日志、崩溃信息和请求失败信息。", "使用量统计、请求次数和服务所需的操作记录。"] },
      { title: "2. 使用目的", items: ["用于身份校验、授权激活、设备管理、服务连接和功能交付。", "用于统计用量、排查故障、定位异常和提供售后支持。", "用于安全风控、异常检测和保障服务稳定。"] },
      { title: "3. 存储与共享", paragraphs: ["相关数据可能保存在本地配置、应用存储和服务端记录中，保留期限以业务需要和法律要求为准。", "除法律法规要求、您主动授权或实现服务所必需外，不会向无关第三方出售您的个人信息。"] },
      { title: "4. 联系我们", paragraphs: ["如您需要访问、更正或删除个人信息，可通过软件内售后入口联系我们。"] },
    ],
  },
};

function dataText(data: Record<string, unknown>, ...keys: string[]) {
  const wanted = new Set(keys.map((key) => key.toLowerCase().replaceAll("_", "")));
  const visit = (value: unknown): string => {
    if (!value || typeof value !== "object") return "";
    for (const [key, child] of Object.entries(value)) {
      if (wanted.has(key.toLowerCase().replaceAll("_", "")) && typeof child === "string" && child.trim()) return child.trim();
      const nested = visit(child);
      if (nested) return nested;
    }
    return "";
  };
  return visit(data);
}

export function LegalSupportCard() {
  const { license } = useAppStore();
  const message = useMessage();
  const [document, setDocument] = useState<DocumentKey | null>(null);
  const data = license.data ?? {};
  const notice = dataText(data, "announcement", "notice", "content") || t("暂无公告");
  const afterSales = dataText(data, "after_sale_detail", "afterSaleDetail", "after_sales") || t("暂未配置售后联系方式");
  const purchaseUrl = dataText(data, "purchase_url", "purchaseUrl");
  const helpUrl = dataText(data, "help_url", "helpUrl");
  const active = useMemo(() => {
    if (!document) return null;
    if (document === "notice") return { title: t("公告"), intro: notice, sections: [] };
    if (document === "afterSales") return { title: t("售后支持"), intro: afterSales, sections: [] };
    return documents[document];
  }, [document, notice, afterSales]);

  const openUrl = async (url: string, missingMessage: string) => {
    if (!url) { message(missingMessage); return; }
    try { await api.openExternalUrl(url); }
    catch (cause) { message(cause instanceof Error ? cause.message : String(cause)); }
  };

  return <>
    <TitledCard title={t("公告与帮助")}>
      <div className={styles.body}>
        <div className={styles.actions}>
          <Button size="small" onClick={() => setDocument("notice")}>{t("查看公告")}</Button>
          <Button size="small" onClick={() => setDocument("agreement")}>{t("用户协议")}</Button>
          <Button size="small" onClick={() => setDocument("privacy")}>{t("隐私政策")}</Button>
          <Button size="small" onClick={() => setDocument("afterSales")}>{t("售后支持")}</Button>
          <Button variant="primary" size="small" onClick={() => void openUrl(purchaseUrl, t("暂未配置购买地址"))}>{t("购买卡密")}</Button>
          <Button size="small" onClick={() => void openUrl(helpUrl, t("暂未配置帮助文档地址"))}>{t("帮助文档")}</Button>
        </div>
      </div>
    </TitledCard>
    <Modal open={active !== null} title={active?.title ?? ""} compact onClose={() => setDocument(null)}>
      {active && <div className={styles.document}>
        <p className={styles.intro}>{active.intro}</p>
        {active.sections.map((section) => <section key={section.title}>
          <strong>{section.title}</strong>
          {section.paragraphs?.map((paragraph) => <p key={paragraph}>{paragraph}</p>)}
          {section.items && <ul>{section.items.map((item) => <li key={item}>{item}</li>)}</ul>}
        </section>)}
      </div>}
    </Modal>
  </>;
}
