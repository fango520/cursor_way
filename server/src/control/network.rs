//! Network diagnostics exposed to the desktop settings page.
use std::{net::IpAddr, time::Instant};

use axum::{extract::State, Json};
use serde::Serialize;
use tokio::net::lookup_host;

use crate::{local_app::CursorHarnessStatus, Result};

use super::ControlService;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkDiagnosticResult {
    pub overall_status: String,
    pub summary: String,
    pub checked_at: String,
    pub items: Vec<NetworkDiagnosticItem>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkDiagnosticItem {
    pub key: String,
    pub title: String,
    pub status: String,
    pub detail: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub suggestion: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

pub async fn run(State(service): State<ControlService>) -> Result<Json<NetworkDiagnosticResult>> {
    Ok(Json(service.network_diagnostics().await?))
}

impl ControlService {
    pub async fn network_diagnostics(&self) -> Result<NetworkDiagnosticResult> {
        let mut items = Vec::with_capacity(5);
        items.push(check_dns().await);
        items.push(check_local_proxy(self.cursor_harness().status().await?));
        items.push(check_outbound_proxy(self.proxy_settings().await?));
        items.push(
            check_http(
                self,
                "cursor.vei1.com",
                "licenseService",
                "授权服务连通性检测",
            )
            .await,
        );
        items.push(check_http(self, "api.xai.vin", "modelService", "模型服务连通性检测").await);

        let errors = items.iter().filter(|item| item.status == "error").count();
        let warnings = items.iter().filter(|item| item.status == "warning").count();
        let overall_status = if errors > 0 {
            "error"
        } else if warnings > 0 {
            "warning"
        } else {
            "success"
        };
        let summary = if errors > 0 {
            format!("{errors} 项异常，建议按提示排查")
        } else if warnings > 0 {
            format!("{warnings} 项需要关注")
        } else {
            "网络检测正常".into()
        };
        Ok(NetworkDiagnosticResult {
            overall_status: overall_status.into(),
            summary,
            checked_at: chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            items,
        })
    }
}

async fn check_dns() -> NetworkDiagnosticItem {
    let started = Instant::now();
    let mut success = 0;
    let mut failed = Vec::new();
    for (host, label) in [("cursor.vei1.com", "授权服务"), ("api.xai.vin", "模型服务")] {
        match tokio::time::timeout(std::time::Duration::from_secs(5), lookup_host((host, 443)))
            .await
        {
            Ok(Ok(addresses)) => {
                if addresses
                    .into_iter()
                    .any(|address| matches!(address.ip(), IpAddr::V4(_) | IpAddr::V6(_)))
                {
                    success += 1;
                } else {
                    failed.push(label);
                }
            }
            _ => failed.push(label),
        }
    }
    let (status, detail, suggestion) = match success {
        2 => (
            "success",
            "授权服务和模型服务地址解析正常".into(),
            String::new(),
        ),
        1 => (
            "warning",
            format!("部分服务地址解析成功；失败项：{}", failed.join("、")),
            "若后续连通性也失败，请优先检查 DNS、运营商网络或安全软件拦截。".into(),
        ),
        _ => (
            "error",
            "授权服务和模型服务地址均无法解析".into(),
            "请检查本机网络、DNS 设置、防火墙，或切换网络后重新检测。".into(),
        ),
    };
    NetworkDiagnosticItem {
        key: "dns".into(),
        title: "DNS 连通性检测".into(),
        status: status.into(),
        detail,
        suggestion,
        duration_ms: Some(started.elapsed().as_millis() as u64),
    }
}

fn check_local_proxy(status: CursorHarnessStatus) -> NetworkDiagnosticItem {
    let ok = matches!(
        &status.integration,
        crate::local_app::IntegrationState::Enabled
    ) && status.settings_applied;
    let detail = match (&status.integration, status.settings_applied) {
        (crate::local_app::IntegrationState::Enabled, true) => format!(
            "本地代理已启动{}",
            status
                .proxy_url
                .map(|url| format!("：{url}"))
                .unwrap_or_default()
        ),
        _ => "内置后端或本地代理未完整启动".into(),
    };
    NetworkDiagnosticItem {
        key: "localProxy".into(),
        title: "本地代理状态检测".into(),
        status: if ok { "success" } else { "warning" }.into(),
        detail,
        suggestion: if ok {
            String::new()
        } else {
            "如需让 Cursor 走本插件，请先开启 Cursor 接管。".into()
        },
        duration_ms: None,
    }
}

fn check_outbound_proxy(settings: crate::store::ProxySettings) -> NetworkDiagnosticItem {
    let custom = settings.mode.is_custom();
    NetworkDiagnosticItem {
        key: "outboundProxy".into(),
        title: "出站代理状态".into(),
        status: if custom { "success" } else { "info" }.into(),
        detail: if custom {
            format!("自定义代理已启用：{}", settings.address)
        } else {
            "未配置自定义代理，当前按系统默认网络访问".into()
        },
        suggestion: if custom {
            String::new()
        } else {
            "直连失败时，可在设置中配置可用的 HTTP/HTTPS 代理后重试。".into()
        },
        duration_ms: None,
    }
}

async fn check_http(
    service: &ControlService,
    host: &str,
    key: &str,
    title: &str,
) -> NetworkDiagnosticItem {
    let started = Instant::now();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        let client = service.network_client().await?;
        Ok::<_, crate::Error>(client.head(format!("https://{host}/")).send().await?)
    })
    .await;
    match result {
        Ok(Ok(response)) => {
            let code = response.status().as_u16();
            NetworkDiagnosticItem {
                key: key.into(),
                title: title.into(),
                status: if code >= 500 { "warning" } else { "success" }.into(),
                detail: format!("{host}已响应：HTTP {code}"),
                suggestion: if code >= 500 {
                    "远端服务已可达，但当前返回服务端错误，请稍后重试。".into()
                } else {
                    String::new()
                },
                duration_ms: Some(started.elapsed().as_millis() as u64),
            }
        }
        Ok(Err(error)) => NetworkDiagnosticItem {
            key: key.into(),
            title: title.into(),
            status: "error".into(),
            detail: format!("无法连接 {host}：网络、DNS、代理或防火墙可能阻止了请求"),
            suggestion: format!("请检查网络、代理或安全软件后重试；原始错误：{}", error),
            duration_ms: Some(started.elapsed().as_millis() as u64),
        },
        Err(_) => NetworkDiagnosticItem {
            key: key.into(),
            title: title.into(),
            status: "error".into(),
            detail: format!("无法连接 {host}：请求超时"),
            suggestion: "请检查网络、代理或安全软件后重试。".into(),
            duration_ms: Some(started.elapsed().as_millis() as u64),
        },
    }
}
