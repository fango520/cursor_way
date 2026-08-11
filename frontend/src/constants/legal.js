export const LEGAL_AGREEMENT_VERSION = "v1";
export const LEGAL_AGREEMENT_STORAGE_KEY = "cursor-client:agreements:v1";

export const LEGAL_DOCUMENT_ORDER = ["userAgreement", "privacyPolicy"];

export const LEGAL_DOCUMENTS = {
  userAgreement: {
    key: "userAgreement",
    title: "用户协议",
    intro: "在您开始使用本软件前，请先阅读并同意以下条款。",
    sections: [
      {
        title: "1. 服务说明",
        paragraphs: [
          "本软件用于提供账号授权、服务连接、使用统计、设备管理和相关辅助功能，实际可用功能以软件当前版本和服务器配置为准。",
          "本软件可能因版本更新、网络状态、第三方服务变更或服务器策略调整而发生功能变化、中断或停止。",
        ],
      },
      {
        title: "2. 使用规范",
        items: [
          "您应保证提交的激活码、设备信息和其他资料真实、合法、有效。",
          "您不得以任何方式逆向、破解、篡改、绕过授权校验或干扰软件正常运行。",
          "您不得利用本软件从事违法违规、侵害他人权益或损害平台秩序的行为。",
          "您应妥善保管激活码、账号信息和本地数据，因个人保管不当造成的后果由您自行承担。",
        ],
      },
      {
        title: "3. 授权与设备",
        paragraphs: [
          "软件中的授权、设备绑定、设备解绑和使用次数等数据可能会与服务端同步，用于完成身份识别、风控控制和售后支持。",
          "若您主动解绑、退出授权或更换设备，相关状态可能会同步清空或重置。",
        ],
      },
      {
        title: "4. 风险与免责",
        items: [
          "本软件按现有状态提供，不对持续可用、无错误、无中断作出绝对保证。",
          "因网络波动、第三方接口异常、系统兼容性问题、系统更新、自然灾害或其他不可抗力造成的损失，软件方在法律允许范围内不承担超出法定责任之外的责任。",
          "您应自行判断并承担使用本软件及其输出结果的业务风险。",
        ],
      },
      {
        title: "5. 知识产权",
        paragraphs: [
          "本软件及其相关界面、文案、结构、标识和随附资料的知识产权归开发者或权利人所有。",
          "未经授权，您不得复制、传播、转售、出租、镜像或用于其他超出许可范围的用途。",
        ],
      },
      {
        title: "6. 协议更新与适用",
        paragraphs: [
          "开发者有权在法律允许范围内更新本协议，并通过软件内提示、弹窗或公告方式发布。",
          "如果您继续使用本软件，即视为接受更新后的协议内容。",
        ],
      },
    ],
  },
  privacyPolicy: {
    key: "privacyPolicy",
    title: "隐私政策",
    intro: "我们重视您的隐私，并会在必要范围内收集和使用信息。",
    sections: [
      {
        title: "1. 可能收集的信息",
        items: [
          "激活码、授权状态、设备解绑状态、软件版本和服务状态。",
          "设备标识、运行环境、错误日志、崩溃信息和请求失败信息。",
          "使用量统计、请求次数、功能点击记录和与服务相关的必要操作记录。",
          "您主动提供给售后支持的联系方式、问题描述和附件内容。",
        ],
      },
      {
        title: "2. 使用目的",
        items: [
          "用于身份校验、授权激活、设备管理、服务连接和功能交付。",
          "用于统计用量、排查故障、定位异常、优化体验和提供售后支持。",
          "用于安全风控、异常检测、反作弊和保障服务稳定。",
        ],
      },
      {
        title: "3. 存储与共享",
        paragraphs: [
          "相关数据可能保存在本地配置、浏览器存储和服务端记录中，保留期限以业务需要和法律要求为准。",
          "除法律法规要求、您主动授权或为实现服务所必需外，我们不会向无关第三方出售您的个人信息。",
        ],
      },
      {
        title: "4. 您的权利",
        items: [
          "您可以通过软件中的解绑、退出授权或清理本地数据等方式管理相关信息。",
          "如您需要访问、更正或删除个人信息，可通过售后渠道联系我们。",
        ],
      },
      {
        title: "5. 安全措施",
        paragraphs: [
          "我们会采取合理的技术和管理措施保护信息安全，但无法保证绝对安全。",
          "请您不要在不受信任的设备或网络环境中保存高敏感信息。",
        ],
      },
      {
        title: "6. 未成年人与跨境",
        paragraphs: [
          "本软件主要面向具备完全民事行为能力的用户；如您不具备相应民事行为能力，请在监护人同意和指导下使用。",
          "若业务涉及跨境传输、第三方服务或境外节点，相关处理可能受不同地区法律约束。",
        ],
      },
      {
        title: "7. 政策更新与联系",
        paragraphs: [
          "我们可能根据功能变化、法律要求或运营调整更新本政策。",
          "如您对隐私问题有疑问，可通过软件内售后入口或帮助文档联系我们。",
        ],
      },
    ],
  },
};

function canUseLocalStorage() {
  return typeof window !== "undefined" && typeof window.localStorage !== "undefined";
}

function readAgreementRecord() {
  if (!canUseLocalStorage()) {
    return null;
  }
  try {
    const raw = window.localStorage.getItem(LEGAL_AGREEMENT_STORAGE_KEY);
    if (!raw) {
      return null;
    }
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object") {
      return null;
    }
    return parsed;
  } catch (_error) {
    return null;
  }
}

export function hasAcceptedLegalAgreement() {
  const record = readAgreementRecord();
  return Boolean(
    record
    && record.accepted === true
    && record.version === LEGAL_AGREEMENT_VERSION,
  );
}

export function saveLegalAgreementAcceptance() {
  if (!canUseLocalStorage()) {
    return false;
  }
  try {
    window.localStorage.setItem(
      LEGAL_AGREEMENT_STORAGE_KEY,
      JSON.stringify({
        accepted: true,
        version: LEGAL_AGREEMENT_VERSION,
        acceptedAt: new Date().toISOString(),
      }),
    );
    return true;
  } catch (_error) {
    return false;
  }
}

export function getLegalDocument(key) {
  return LEGAL_DOCUMENTS[key] || LEGAL_DOCUMENTS.userAgreement;
}
