//! Network diagnostics exposed to the desktop settings page.
use std::{
    convert::Infallible,
    net::IpAddr,
    time::{Duration, Instant},
};

use axum::{
    extract::State,
    response::sse::{Event, KeepAlive, Sse},
};
use serde::Serialize;
use tokio::net::lookup_host;

use crate::local_app::{
    CursorCaptureEvent, CursorCaptureSnapshot, CursorCaptureStage, CursorHarnessStatus,
};

use super::ControlService;

const CURSOR_ACTIVITY_WINDOW_MS: i64 = 5 * 60 * 1_000;
const HTTPS_PROBE_TIMEOUT: Duration = Duration::from_secs(15);
const NETWORK_CHECK_COUNT: usize = 6;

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
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<NetworkDiagnosticStep>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkDiagnosticStep {
    pub title: String,
    pub status: String,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum NetworkDiagnosticEvent {
    Progress {
        key: String,
        title: String,
        completed: usize,
        total: usize,
    },
    Item {
        item: NetworkDiagnosticItem,
        completed: usize,
        total: usize,
    },
    Complete {
        result: NetworkDiagnosticResult,
    },
}

pub async fn run(
    State(service): State<ControlService>,
) -> Sse<impl futures_util::Stream<Item = std::result::Result<Event, Infallible>>> {
    let stream = async_stream::stream! {
        let mut items = Vec::with_capacity(NETWORK_CHECK_COUNT);
        let mut completed = 0;

        yield Ok(sse_event(NetworkDiagnosticEvent::Progress {
            key: "dns".into(),
            title: "DNS 连通性检测".into(),
            completed,
            total: NETWORK_CHECK_COUNT,
        }));
        let dns_item = check_dns().await;
        items.push(dns_item.clone());
        completed += 1;
        yield Ok(sse_event(NetworkDiagnosticEvent::Item {
            item: dns_item,
            completed,
            total: NETWORK_CHECK_COUNT,
        }));

        yield Ok(sse_event(NetworkDiagnosticEvent::Progress {
            key: "localProxy".into(),
            title: "本地代理状态检测".into(),
            completed,
            total: NETWORK_CHECK_COUNT,
        }));
        let harness = service.cursor_harness();
        let (local_proxy_item, communication_item) = match harness.status().await {
            Ok(status) => {
                let proxy_enabled = status.settings_applied
                    && matches!(
                        &status.integration,
                        crate::local_app::IntegrationState::Enabled
                    );
                let communication = analyze_cursor_communication(
                    harness.cursor_capture(),
                    proxy_enabled,
                );
                (check_local_proxy(status), communication)
            }
            Err(_) => (
                diagnostic_item(
                    "localProxy",
                    "本地代理状态检测",
                    "error",
                    "无法读取本机接管服务状态",
                    "重启软件后重新检测；若问题持续，请检查本机服务是否正常启动。",
                ),
                diagnostic_item(
                    "cursorCommunication",
                    "Cursor 与软件通信分析",
                    "info",
                    "无法读取本机接管服务状态，暂时无法判断 Cursor 与软件的通信情况",
                    "重启软件后重新检测。",
                ),
            ),
        };
        items.push(local_proxy_item.clone());
        completed += 1;
        yield Ok(sse_event(NetworkDiagnosticEvent::Item {
            item: local_proxy_item,
            completed,
            total: NETWORK_CHECK_COUNT,
        }));

        yield Ok(sse_event(NetworkDiagnosticEvent::Progress {
            key: "cursorCommunication".into(),
            title: "Cursor 与软件通信分析".into(),
            completed,
            total: NETWORK_CHECK_COUNT,
        }));
        items.push(communication_item.clone());
        completed += 1;
        yield Ok(sse_event(NetworkDiagnosticEvent::Item {
            item: communication_item,
            completed,
            total: NETWORK_CHECK_COUNT,
        }));

        yield Ok(sse_event(NetworkDiagnosticEvent::Progress {
            key: "outboundProxy".into(),
            title: "出站代理状态".into(),
            completed,
            total: NETWORK_CHECK_COUNT,
        }));
        let (outbound_item, route_label) = match service.proxy_settings().await {
            Ok(settings) => {
                let route_label = if settings.mode.is_custom() {
                    "软件自定义代理（地址已隐藏）"
                } else {
                    "操作系统系统代理"
                };
                (check_outbound_proxy(settings), route_label)
            }
            Err(_) => (
                diagnostic_item(
                    "outboundProxy",
                    "出站代理状态",
                    "warning",
                    "无法读取软件的出站代理设置",
                    "检查设置中的代理模式后重新检测。",
                ),
                "当前出站代理设置",
            ),
        };
        items.push(outbound_item.clone());
        completed += 1;
        yield Ok(sse_event(NetworkDiagnosticEvent::Item {
            item: outbound_item,
            completed,
            total: NETWORK_CHECK_COUNT,
        }));

        yield Ok(sse_event(NetworkDiagnosticEvent::Progress {
            key: "licenseService".into(),
            title: "授权服务 HTTPS 探测".into(),
            completed,
            total: NETWORK_CHECK_COUNT,
        }));
        let license_item = check_http(
            &service,
            "cursor.vei1.com",
            "licenseService",
            "授权服务 HTTPS 探测",
            true,
            route_label,
        )
        .await;
        items.push(license_item.clone());
        completed += 1;
        yield Ok(sse_event(NetworkDiagnosticEvent::Item {
            item: license_item,
            completed,
            total: NETWORK_CHECK_COUNT,
        }));

        yield Ok(sse_event(NetworkDiagnosticEvent::Progress {
            key: "modelService".into(),
            title: "模型服务 HTTPS 探测".into(),
            completed,
            total: NETWORK_CHECK_COUNT,
        }));
        let model_item = check_http(
            &service,
            "api.xai.vin",
            "modelService",
            "模型服务 HTTPS 探测",
            false,
            route_label,
        )
        .await;
        items.push(model_item.clone());
        completed += 1;
        yield Ok(sse_event(NetworkDiagnosticEvent::Item {
            item: model_item,
            completed,
            total: NETWORK_CHECK_COUNT,
        }));

        yield Ok(sse_event(NetworkDiagnosticEvent::Complete {
            result: build_result(items),
        }));
    };
    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(10))
            .text("network-diagnostics"),
    )
}

fn sse_event(event: NetworkDiagnosticEvent) -> Event {
    Event::default()
        .json_data(event)
        .expect("network diagnostic event is serializable")
}

fn build_result(items: Vec<NetworkDiagnosticItem>) -> NetworkDiagnosticResult {
    let errors = items.iter().filter(|item| item.status == "error").count();
    let warnings = items.iter().filter(|item| item.status == "warning").count();
    let infos = items.iter().filter(|item| item.status == "info").count();
    let overall_status = if errors > 0 {
        "error"
    } else if warnings > 0 {
        "warning"
    } else if infos > 0 {
        "info"
    } else {
        "success"
    };
    let summary = if errors > 0 {
        format!("{errors} 项异常，建议按提示排查")
    } else if warnings > 0 {
        format!("{warnings} 项需要关注")
    } else if infos > 0 {
        format!("{infos} 项仅完成基础连通性探测")
    } else {
        "网络检测正常".into()
    };
    NetworkDiagnosticResult {
        overall_status: overall_status.into(),
        summary,
        checked_at: chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        items,
    }
}

fn diagnostic_item(
    key: &str,
    title: &str,
    status: &str,
    detail: &str,
    suggestion: &str,
) -> NetworkDiagnosticItem {
    NetworkDiagnosticItem {
        key: key.into(),
        title: title.into(),
        status: status.into(),
        detail: detail.into(),
        suggestion: suggestion.into(),
        duration_ms: None,
        steps: Vec::new(),
    }
}

async fn check_dns() -> NetworkDiagnosticItem {
    let started = Instant::now();
    let mut resolved = Vec::new();
    let mut failed = Vec::new();
    let mut virtual_ip = false;
    for (host, label) in [("cursor.vei1.com", "授权服务"), ("api.xai.vin", "模型服务")] {
        match tokio::time::timeout(std::time::Duration::from_secs(5), lookup_host((host, 443)))
            .await
        {
            Ok(Ok(addresses)) => {
                let mut ips = addresses.map(|address| address.ip()).collect::<Vec<_>>();
                ips.sort();
                ips.dedup();
                if ips.is_empty() {
                    failed.push(label);
                } else {
                    virtual_ip |= ips.iter().any(is_common_tun_virtual_ip);
                    resolved.push(label);
                }
            }
            _ => failed.push(label),
        }
    }
    let resolved_count = resolved.len();
    let (status, detail, suggestion) = if resolved_count == 2 && virtual_ip {
        (
            "info",
            "系统 DNS 已解析授权服务和模型服务；检测到 TUN 或假 IP DNS 特征，具体地址已隐藏".into(),
            "DNS 解析成功不代表 HTTPS 服务可达；TUN、Hosts 或代理软件仍可能改变实际连接路径。"
                .into(),
        )
    } else if resolved_count == 2 {
        (
            "success",
            "系统 DNS 已解析授权服务和模型服务；具体域名和 IP 已隐藏".into(),
            String::new(),
        )
    } else if resolved_count == 1 {
        (
            "warning",
            format!(
                "部分服务解析成功：{}；解析失败：{}",
                resolved.join("；"),
                failed.join("、")
            ),
            "检查系统 DNS、Hosts、TUN 或安全软件；具体域名和 IP 已隐藏。".into(),
        )
    } else {
        (
            "error",
            "授权服务和模型服务地址均无法解析".into(),
            "请检查本机网络、DNS 设置、防火墙，或切换网络后重新检测。".into(),
        )
    };
    NetworkDiagnosticItem {
        key: "dns".into(),
        title: "DNS 连通性检测".into(),
        status: status.into(),
        detail,
        suggestion,
        duration_ms: Some(started.elapsed().as_millis() as u64),
        steps: Vec::new(),
    }
}

fn is_common_tun_virtual_ip(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let octets = ip.octets();
            octets[0] == 198 && (18..=19).contains(&octets[1])
        }
        IpAddr::V6(_) => false,
    }
}

fn check_local_proxy(status: CursorHarnessStatus) -> NetworkDiagnosticItem {
    let ok = matches!(
        &status.integration,
        crate::local_app::IntegrationState::Enabled
    ) && status.settings_applied;
    let detail = match (&status.integration, status.settings_applied) {
        (crate::local_app::IntegrationState::Enabled, true) => {
            "本地代理已启动，Cursor 接管设置已应用".into()
        }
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
        steps: Vec::new(),
    }
}

fn check_outbound_proxy(settings: crate::store::ProxySettings) -> NetworkDiagnosticItem {
    let custom = settings.mode.is_custom();
    NetworkDiagnosticItem {
        key: "outboundProxy".into(),
        title: "出站代理状态".into(),
        status: if custom { "success" } else { "info" }.into(),
        detail: if custom {
            "软件使用自定义出站代理；代理地址已隐藏".into()
        } else {
            "软件遵循操作系统系统代理设置；本地代理软件或 VPN/TUN 可能影响探测".into()
        },
        suggestion: if custom {
            "HTTPS 探测会使用此自定义代理；若失败，请检查代理是否可用。".into()
        } else {
            "Windows/macOS 系统代理以及 TUN 模式可能改变探测路径；代理地址不会显示。".into()
        },
        duration_ms: None,
        steps: Vec::new(),
    }
}

async fn check_http(
    service: &ControlService,
    host: &str,
    key: &str,
    title: &str,
    root_404_is_expected: bool,
    route_label: &str,
) -> NetworkDiagnosticItem {
    let started = Instant::now();
    let result = tokio::time::timeout(HTTPS_PROBE_TIMEOUT, async {
        let client = service.network_client().await.ok()?;
        Some(client.get(format!("https://{host}/")).send().await)
    })
    .await;
    match result {
        Ok(Some(Ok(response))) => {
            let code = response.status().as_u16();
            let status = http_probe_status(code, root_404_is_expected);
            let (detail, suggestion) = if root_404_is_expected && code == 404 {
                (
                    format!("HTTPS GET / 已收到 HTTP 404；根路径返回 404 属于可达，探测走{route_label}"),
                    String::new(),
                )
            } else if code >= 500 {
                (
                    format!("HTTPS GET / 已收到 HTTP {code}；网络链路可达，但远端服务或网关返回错误（走{route_label}）"),
                    "此项只检查 HTTPS 端点，不代表具体业务 API 可用。".into(),
                )
            } else if code >= 400 {
                (
                    format!("HTTPS GET / 已收到 HTTP {code}；端点可达，但根路径不是业务健康检查接口（走{route_label}）"),
                    "此项只确认 HTTPS 端点有响应，不代表具体业务 API 可用。".into(),
                )
            } else {
                (
                    format!("HTTPS GET / 已收到 HTTP {code}（走{route_label}）"),
                    "此项只检查 HTTPS 根路径，不代表具体 API 或模型请求可用。".into(),
                )
            };
            NetworkDiagnosticItem {
                key: key.into(),
                title: title.into(),
                status: status.into(),
                detail,
                suggestion,
                duration_ms: Some(started.elapsed().as_millis() as u64),
                steps: vec![
                    NetworkDiagnosticStep {
                        title: "请求".into(),
                        status: "success".into(),
                        detail: format!("HTTPS GET /，使用{route_label}"),
                    },
                    NetworkDiagnosticStep {
                        title: "服务响应".into(),
                        status: status.into(),
                        detail: format!("收到 HTTP {code}"),
                    },
                ],
            }
        }
        Ok(Some(Err(error))) => {
            let detail = if error.is_timeout() {
                format!(
                    "HTTPS GET / 使用{route_label}探测失败：请求超时（上限 {} 秒）",
                    HTTPS_PROBE_TIMEOUT.as_secs()
                )
            } else if error.is_connect() {
                format!("HTTPS GET / 使用{route_label}探测失败：无法建立 TLS/网络连接")
            } else {
                format!("HTTPS GET / 使用{route_label}探测失败：请求或 TLS 处理异常")
            };
            NetworkDiagnosticItem {
                key: key.into(),
                title: title.into(),
                status: "error".into(),
                detail,
                suggestion: "检查软件当前使用的系统代理或自定义代理、TUN/DNS 和安全软件后重试；探测不会显示域名、IP、代理地址或原始错误。".into(),
                duration_ms: Some(started.elapsed().as_millis() as u64),
                steps: vec![
                    NetworkDiagnosticStep {
                        title: "请求".into(),
                        status: "error".into(),
                        detail: format!("HTTPS GET /，使用{route_label}"),
                    },
                    NetworkDiagnosticStep {
                        title: "错误分类".into(),
                        status: "error".into(),
                        detail: if error.is_timeout() {
                            format!("超过 {} 秒探测上限", HTTPS_PROBE_TIMEOUT.as_secs())
                        } else if error.is_connect() {
                            "连接或 TLS 握手未完成".into()
                        } else {
                            "请求或 TLS 处理失败".into()
                        },
                    },
                ],
            }
        }
        Ok(None) => NetworkDiagnosticItem {
            key: key.into(),
            title: title.into(),
            status: "error".into(),
            detail: format!("无法按{route_label}创建 HTTPS 探测客户端"),
            suggestion: "检查代理设置是否有效后重试；代理地址和底层错误详情已隐藏。".into(),
            duration_ms: Some(started.elapsed().as_millis() as u64),
            steps: vec![NetworkDiagnosticStep {
                title: "请求".into(),
                status: "error".into(),
                detail: format!("无法创建使用{route_label}的探测客户端"),
            }],
        },
        Err(_) => NetworkDiagnosticItem {
            key: key.into(),
            title: title.into(),
            status: "error".into(),
            detail: format!(
                "HTTPS GET / 使用{route_label}探测超时（超过 {} 秒）",
                HTTPS_PROBE_TIMEOUT.as_secs()
            ),
            suggestion: "检查软件当前使用的系统代理或自定义代理、TUN/DNS 和安全软件后重试；目标网址和网络错误详情已隐藏。".into(),
            duration_ms: Some(started.elapsed().as_millis() as u64),
            steps: vec![
                NetworkDiagnosticStep {
                    title: "请求".into(),
                    status: "error".into(),
                    detail: format!("HTTPS GET /，使用{route_label}"),
                },
                NetworkDiagnosticStep {
                    title: "错误分类".into(),
                    status: "error".into(),
                    detail: format!("超过 {} 秒探测上限", HTTPS_PROBE_TIMEOUT.as_secs()),
                },
            ],
        },
    }
}

fn http_probe_status(code: u16, root_404_is_expected: bool) -> &'static str {
    if (root_404_is_expected && code == 404) || code < 400 {
        "success"
    } else if code < 500 {
        "info"
    } else {
        "warning"
    }
}

fn analyze_cursor_communication(
    snapshot: CursorCaptureSnapshot,
    proxy_enabled: bool,
) -> NetworkDiagnosticItem {
    let now = chrono::Utc::now().timestamp_millis();
    let recent = snapshot
        .events
        .into_iter()
        .filter(|event| {
            now.saturating_sub(event.timestamp_ms) <= CURSOR_ACTIVITY_WINDOW_MS
                && event.timestamp_ms <= now
        })
        .collect::<Vec<_>>();
    let item = |status: &str,
                detail: String,
                suggestion: String,
                steps: Vec<NetworkDiagnosticStep>| NetworkDiagnosticItem {
        key: "cursorCommunication".into(),
        title: "Cursor 与软件通信分析".into(),
        status: status.into(),
        detail,
        suggestion,
        duration_ms: None,
        steps,
    };
    let uncorrelated_steps = cursor_communication_steps(proxy_enabled, &recent, None);

    if !proxy_enabled {
        return item(
            "info",
            "Cursor 接管服务当前未启用，暂时无法分析 Cursor 与软件之间的通信".into(),
            "先启动 Cursor 接管服务，再在 Cursor 中发送一条测试消息并重新检测。".into(),
            uncorrelated_steps,
        );
    }

    if recent.is_empty() {
        return item(
            "info",
            "近 5 分钟没有观察到 Cursor 请求，暂时无法判断两者的通信状态".into(),
            "确认已开启 Cursor 接管后，在 Cursor 中发送一条测试消息，再重新运行网络检测。".into(),
            uncorrelated_steps,
        );
    }

    let latest_request = recent
        .iter()
        .filter(|event| matches!(event.stage, CursorCaptureStage::DecryptedRequest))
        .max_by_key(|event| event.timestamp_ms);
    let latest_chat_request = recent
        .iter()
        .filter(|event| {
            event.stage == CursorCaptureStage::WebSocketInvocationCompleted
                || (event.stage == CursorCaptureStage::DecryptedRequest
                    && is_cursor_chat_request(event))
        })
        .max_by_key(|event| event.timestamp_ms);
    if let Some(request) = latest_chat_request.or(latest_request) {
        let request_steps =
            cursor_communication_steps(proxy_enabled, &recent, request.request_id.as_deref());
        if request.stage == CursorCaptureStage::WebSocketInvocationCompleted {
            let success = request.detail.as_deref() == Some("completed");
            return item(
                if success { "success" } else { "warning" },
                if success {
                    "Cursor 已通过 WebSocket 收到模型响应。".into()
                } else {
                    "Cursor 与软件的 WebSocket 通信正常，本次模型请求返回错误。".into()
                },
                "模型请求的结果可在 Cursor Way 的调用记录中查看。".into(),
                request_steps,
            );
        }
        let matching = recent
            .iter()
            .filter(|event| {
                request.request_id.is_some()
                    && event.request_id == request.request_id
                    && event.timestamp_ms >= request.timestamp_ms
            })
            .collect::<Vec<_>>();
        let backend_result = matching
            .iter()
            .copied()
            .filter(|event| {
                matches!(
                    event.stage,
                    CursorCaptureStage::BackendForwardStarted
                        | CursorCaptureStage::BackendResponse
                        | CursorCaptureStage::BackendError
                )
            })
            .max_by_key(|event| event.timestamp_ms);
        let proxy_result = matching
            .iter()
            .copied()
            .filter(|event| {
                matches!(
                    event.stage,
                    CursorCaptureStage::ProxyResponse | CursorCaptureStage::ProxyError
                )
            })
            .max_by_key(|event| event.timestamp_ms);

        if let Some(error) = backend_result
            .filter(|event| matches!(event.stage, CursorCaptureStage::BackendError))
            .or_else(|| {
                proxy_result.filter(|event| matches!(event.stage, CursorCaptureStage::ProxyError))
            })
        {
            let detail = match error.stage {
                CursorCaptureStage::BackendError
                    if error.route.as_deref() == Some("internal_service") =>
                {
                    format!(
                        "Cursor 请求已被软件解密并接收，但软件后端处理失败：{}",
                        capture_error_label(error.detail.as_deref())
                    )
                }
                CursorCaptureStage::BackendError => format!(
                    "Cursor 请求已被软件解密并接收，但转发到上游失败：{}",
                    capture_error_label(error.detail.as_deref())
                ),
                _ => format!(
                    "Cursor 请求已到达本地代理，但代理转发失败：{}",
                    capture_error_label(error.detail.as_deref())
                ),
            };
            let detail = format!("{detail}{}", elapsed_suffix(error));
            return item(
                "error",
                detail,
                "检查网络代理、防火墙和模型服务连通性；重新发送一条消息后再次检测。".into(),
                request_steps,
            );
        }

        let proxy_response =
            proxy_result.filter(|event| event.stage == CursorCaptureStage::ProxyResponse);
        if request.route.as_deref() == Some("local_run_inference") {
            if let Some(response) = proxy_response {
                return if response.status == Some(101) {
                    item(
                        "success",
                        request.host.as_deref().map_or_else(
                            || "Cursor 与软件已完成 WebSocket 握手（HTTP 101）。".into(),
                            |host| {
                                format!("Cursor 与软件已完成 WebSocket 握手（HTTP 101，{host}）。")
                            },
                        ),
                        "模型请求的结果可在 Cursor Way 的调用记录中查看。".into(),
                        request_steps,
                    )
                } else {
                    item(
                        "warning",
                        format!(
                            "Cursor 请求已到达软件，但 WebSocket 握手失败（HTTP {}）。",
                            response.status.unwrap_or_default()
                        ),
                        "重启 Cursor 后重新发送一条消息并运行检测。".into(),
                        request_steps,
                    )
                };
            }
        }
        if let Some(response) = proxy_response.filter(|event| event.status == Some(401)) {
            let backend_401 = backend_result.filter(|event| {
                event.stage == CursorCaptureStage::BackendResponse && event.status == Some(401)
            });
            let backend_route = backend_401.and_then(|event| event.route.as_deref());
            let direct_tab = request.route.as_deref() == Some("tab_direct")
                && response.route.as_deref() == Some("tab_direct");
            let (cause, suggestion) = match (backend_route, direct_tab) {
                (Some("cursor_upstream"), _) | (None, true) => (
                    "Cursor 上游返回身份验证失败",
                    "请在 Cursor 中退出账号并重新登录，发送一条测试消息后再运行网络检测。",
                ),
                (Some("internal_service"), _) => (
                    "配置的上游服务返回身份验证失败",
                    "请检查对应上游服务的授权配置，再发送一条测试消息。",
                ),
                _ => (
                    "本次请求未通过身份验证，暂时无法确认来源",
                    "请先确认 Cursor 已登录。使用自配模型时，可在 Cursor Way 的「模型测试」中选择当前模型，按测试结果核对 API 密钥。",
                ),
            };
            let elapsed = backend_401.map(elapsed_suffix).unwrap_or_default();
            return item(
                "warning",
                format!("Cursor 与软件的通信正常。{cause}（HTTP 401）{elapsed}。"),
                suggestion.into(),
                request_steps,
            );
        }

        if request.route.as_deref() == Some("tab_direct") {
            if let Some(response) = proxy_response {
                let status = response.status.unwrap_or_default();
                return item(
                    if status >= 400 { "warning" } else { "success" },
                    format!(
                        "Cursor 请求已通过本地代理并收到上游 HTTP {status} 响应{}；当前 Tab 直连模式会绕过软件模型后端",
                        elapsed_suffix(backend_result.unwrap_or(response))
                    ),
                    if status >= 400 {
                        "通信链路正常，但上游返回了错误状态；请检查 Cursor 上游服务或请求内容。".into()
                    } else {
                        String::new()
                    },
                    request_steps,
                );
            }
            return item(
                "warning",
                "Cursor 请求已被本地代理解密，但尚未观察到代理响应返回 Cursor".into(),
                "重新发送一条 Cursor 消息后再次检测；若持续如此，请检查网络代理或防火墙。".into(),
                request_steps,
            );
        }

        if let Some(response) = proxy_response {
            let status = response.status.unwrap_or_default();
            if status >= 400 {
                return item(
                    "warning",
                    format!(
                        "软件已收到 Cursor 请求并返回 HTTP {status}{}；Cursor 与软件之间的通信正常，但请求处理返回错误",
                        elapsed_suffix(backend_result.unwrap_or(response))
                    ),
                    "检查网络检测中的上游探测结果和模型服务配置，必要时查看对应模型的连通性测试。"
                        .into(),
                    request_steps,
                );
            }
            let backend_response_seen = backend_result
                .is_some_and(|event| matches!(event.stage, CursorCaptureStage::BackendResponse));
            return item(
                "success",
                if backend_response_seen {
                    format!(
                        "Cursor 请求已被软件解密、转发并收到响应（HTTP {status}{}）；双向通信正常",
                        backend_result.map(elapsed_suffix).unwrap_or_default()
                    )
                } else {
                    format!("Cursor 请求已到达软件并收到响应（HTTP {status}）；双向通信正常")
                },
                String::new(),
                request_steps,
            );
        }

        if backend_result
            .is_some_and(|event| matches!(event.stage, CursorCaptureStage::BackendResponse))
        {
            return item(
                "info",
                "软件后端已收到上游响应，但暂未观察到代理响应返回 Cursor".into(),
                "等待当前请求结束后重新运行网络检测；若持续如此，请检查本地代理状态。".into(),
                request_steps,
            );
        }
        return item(
            "warning",
            "Cursor 请求已被软件解密并接收，但尚未观察到后端转发或响应".into(),
            "重新发送一条 Cursor 消息后再次检测；若持续如此，请检查软件服务状态。".into(),
            request_steps,
        );
    }

    if let Some(tls) = recent
        .iter()
        .filter(|event| matches!(event.stage, CursorCaptureStage::TlsClientHello))
        .max_by_key(|event| event.timestamp_ms)
    {
        if tls.route.as_deref() == Some("tunneled") {
            return item(
                "warning",
                "已观察到 Cursor TLS 连接，但连接未被软件解密，尚无 HTTP 请求到达证据".into(),
                "检查本地 CA 是否已安装并受信任，以及 Cursor 接管设置是否生效。".into(),
                uncorrelated_steps,
            );
        }
        return item(
            "warning",
            "已观察到 Cursor TLS 握手，但尚未收到解密后的 HTTP 请求".into(),
            "检查系统是否信任本地 CA；关闭并重新启动 Cursor 后再测试。".into(),
            uncorrelated_steps,
        );
    }

    if recent
        .iter()
        .any(|event| matches!(event.stage, CursorCaptureStage::ConnectInterception))
    {
        return item(
            "info",
            "Cursor 已连接到本地代理并进入拦截流程，尚未观察到 TLS 握手".into(),
            "在 Cursor 中发送一条测试消息后重新运行网络检测。".into(),
            uncorrelated_steps,
        );
    }

    item(
        "info",
        "观察到 Cursor 与本地代理建立连接，尚无足够数据判断请求是否被接管".into(),
        "在 Cursor 中发送一条测试消息后重新运行网络检测。".into(),
        uncorrelated_steps,
    )
}

fn cursor_communication_steps(
    proxy_enabled: bool,
    recent: &[CursorCaptureEvent],
    request_id: Option<&str>,
) -> Vec<NetworkDiagnosticStep> {
    let mut steps = vec![communication_step(
        "接管配置",
        if proxy_enabled { "success" } else { "info" },
        if proxy_enabled {
            "本机代理已启动且 Cursor 接管配置已应用"
        } else {
            "Cursor 接管未启用，或当前无法确认接管状态"
        },
    )];

    let connect_seen = recent.iter().any(|event| {
        matches!(
            event.stage,
            CursorCaptureStage::ConnectReceived | CursorCaptureStage::ConnectInterception
        )
    });
    steps.push(communication_step(
        "CONNECT 到达",
        if connect_seen { "success" } else { "info" },
        if recent
            .iter()
            .any(|event| matches!(event.stage, CursorCaptureStage::ConnectReceived))
        {
            "已观察到 Cursor 的 CONNECT 请求到达本机代理"
        } else if connect_seen {
            "已观察到 Cursor 的 CONNECT 请求进入拦截流程"
        } else {
            "近 5 分钟没有 CONNECT 到达本机代理的记录"
        },
    ));

    let tls = recent
        .iter()
        .filter(|event| matches!(event.stage, CursorCaptureStage::TlsClientHello))
        .max_by_key(|event| event.timestamp_ms);
    steps.push(match tls {
        Some(event) if event.route.as_deref() == Some("tunneled") => communication_step(
            "TLS 握手",
            "warning",
            "检测到 TLS 连接，但该连接由代理透传，未被本机 CA 解密",
        ),
        Some(_) => communication_step(
            "TLS 握手",
            "success",
            "已收到 TLS ClientHello，并进入本机证书解密流程",
        ),
        None => communication_step("TLS 握手", "info", "近 5 分钟没有可分析的 TLS 握手记录"),
    });

    let matching = request_id.map(|id| {
        recent
            .iter()
            .filter(|event| event.request_id.as_deref() == Some(id))
            .collect::<Vec<_>>()
    });
    let request = matching.as_ref().and_then(|events| {
        events.iter().rev().copied().find(|event| {
            matches!(
                event.stage,
                CursorCaptureStage::DecryptedRequest
                    | CursorCaptureStage::WebSocketInvocationCompleted
            )
        })
    });
    steps.push(match request {
        Some(_) => communication_step(
            "请求解密",
            "success",
            "Cursor 的 HTTPS 请求已解密并到达软件",
        ),
        None => communication_step("请求解密", "info", "尚未观察到可与本次请求关联的解密请求"),
    });

    let backend = matching.as_ref().and_then(|events| {
        events
            .iter()
            .copied()
            .filter(|event| {
                matches!(
                    event.stage,
                    CursorCaptureStage::BackendForwardStarted
                        | CursorCaptureStage::BackendResponse
                        | CursorCaptureStage::BackendError
                )
            })
            .max_by_key(|event| event.timestamp_ms)
    });
    let direct_tab_route =
        request.is_some_and(|event| event.route.as_deref() == Some("tab_direct"));
    let web_socket_route =
        request.is_some_and(|event| event.route.as_deref() == Some("local_run_inference"));
    let web_socket_result = request
        .filter(|event| event.stage == CursorCaptureStage::WebSocketInvocationCompleted)
        .map(|event| event.detail.as_deref() == Some("completed"));
    steps.push(if web_socket_route {
        match web_socket_result {
            Some(true) => communication_step("模型调用", "success", "本次模型请求已完成"),
            Some(false) => communication_step(
                "模型调用",
                "warning",
                "本次模型请求返回错误，请查看调用记录",
            ),
            None => communication_step(
                "模型调用",
                "info",
                "WebSocket 内的模型调用结果请查看 Cursor Way 的调用记录",
            ),
        }
    } else if direct_tab_route {
        communication_step(
            "插件后端",
            "info",
            "当前请求使用 Tab 直连模式，按配置绕过软件模型后端",
        )
    } else {
        match backend {
            Some(event) if matches!(event.stage, CursorCaptureStage::BackendForwardStarted) => {
                communication_step("插件后端", "info", "软件已发起后端或上游请求，等待响应")
            }
            Some(event) if matches!(event.stage, CursorCaptureStage::BackendResponse) => {
                let status = event.status.unwrap_or_default();
                communication_step(
                    "插件后端",
                    if status >= 400 { "warning" } else { "success" },
                    &format!("后端已收到 HTTP {status} 响应"),
                )
            }
            Some(event) if matches!(event.stage, CursorCaptureStage::BackendError) => {
                communication_step(
                    "插件后端",
                    "error",
                    &format!(
                        "后端请求失败：{}",
                        capture_error_label(event.detail.as_deref())
                    ),
                )
            }
            _ => communication_step("插件后端", "info", "尚未观察到与本次请求关联的后端处理记录"),
        }
    });

    let proxy = matching.as_ref().and_then(|events| {
        events
            .iter()
            .copied()
            .filter(|event| {
                matches!(
                    event.stage,
                    CursorCaptureStage::ProxyResponse | CursorCaptureStage::ProxyError
                )
            })
            .max_by_key(|event| event.timestamp_ms)
    });
    steps.push(match (web_socket_result, proxy) {
        (Some(_), _) => communication_step("响应返回 Cursor", "success", "本机代理已通过 WebSocket 返回模型请求结果"),
        (_, Some(event)) if web_socket_route && event.status == Some(101) => {
            communication_step("响应返回 Cursor", "success", "本机代理已返回 WebSocket 握手响应")
        }
        (_, Some(event)) if matches!(event.stage, CursorCaptureStage::ProxyResponse) => {
            let status = event.status.unwrap_or_default();
            communication_step(
                "响应返回 Cursor",
                if status >= 400 { "warning" } else { "success" },
                &format!(
                    "本机代理已向 Cursor 返回 HTTP {status} 响应；流式响应体完整性需结合 Cursor 端确认"
                ),
            )
        }
        (_, Some(_)) => communication_step(
            "响应返回 Cursor",
            "error",
            "本机代理未能将响应返回给 Cursor",
        ),
        (_, None) => communication_step(
            "响应返回 Cursor",
            "info",
            "尚未观察到本机代理向 Cursor 返回响应",
        ),
    });

    steps
}

fn communication_step(title: &str, status: &str, detail: &str) -> NetworkDiagnosticStep {
    NetworkDiagnosticStep {
        title: title.into(),
        status: status.into(),
        detail: detail.into(),
    }
}

fn is_cursor_chat_request(event: &crate::local_app::CursorCaptureEvent) -> bool {
    event.route.as_deref() == Some("local_run_inference")
        || (event.method.as_deref() == Some("POST")
            && matches!(
                event.path.as_deref(),
                Some("/agent.v1.AgentService/RunSSE" | "/aiserver.v1.BidiService/BidiAppend")
            ))
}

fn elapsed_suffix(event: &crate::local_app::CursorCaptureEvent) -> String {
    event
        .elapsed_ms
        .map(|elapsed| format!("（上游耗时 {elapsed} ms）"))
        .unwrap_or_default()
}

fn capture_error_label(detail: Option<&str>) -> &'static str {
    match detail {
        Some("timeout") => "连接超时",
        Some("connect") => "无法建立上游连接",
        Some("client_configuration") => "代理客户端配置失败",
        Some("request_body_read") => "读取 Cursor 请求失败",
        Some("response_body_read") => "读取上游响应失败",
        Some("proxy_forward") => "本地代理转发失败",
        _ => "请求转发发生错误",
    }
}

#[cfg(test)]
mod tests {
    use super::{analyze_cursor_communication, http_probe_status, is_common_tun_virtual_ip};
    use crate::local_app::{CursorCaptureEvent, CursorCaptureSnapshot, CursorCaptureStage};
    use std::net::IpAddr;

    fn event(
        timestamp_ms: i64,
        stage: CursorCaptureStage,
        route: Option<&str>,
        status: Option<u16>,
        detail: Option<&str>,
    ) -> CursorCaptureEvent {
        CursorCaptureEvent {
            timestamp_ms,
            request_id: Some("test-request".into()),
            stage,
            host: Some("api2.cursor.sh".into()),
            method: Some("POST".into()),
            path: Some("/agent.v1.AgentService/RunSSE".into()),
            route: route.map(str::to_owned),
            status,
            detail: detail.map(str::to_owned),
            elapsed_ms: None,
        }
    }

    #[test]
    fn web_socket_handshake_takes_precedence_over_unrelated_http_401() {
        let start = chrono::Utc::now().timestamp_millis() - 4;
        let mut request = event(
            start + 1,
            CursorCaptureStage::DecryptedRequest,
            Some("local_run_inference"),
            None,
            None,
        );
        request.method = Some("GET".into());
        request.path = Some("/agent/v1/run".into());
        let mut response = request.clone();
        response.timestamp_ms = start + 2;
        response.stage = CursorCaptureStage::ProxyResponse;
        response.status = Some(101);
        let mut background = event(
            start + 3,
            CursorCaptureStage::DecryptedRequest,
            Some("tab_direct"),
            None,
            None,
        );
        background.request_id = Some("background".into());
        background.path = Some("/aiserver.v1.SomeService/BackgroundRequest".into());
        let mut unauthorized = background.clone();
        unauthorized.timestamp_ms = start + 4;
        unauthorized.stage = CursorCaptureStage::ProxyResponse;
        unauthorized.status = Some(401);
        let result = analyze_cursor_communication(
            CursorCaptureSnapshot {
                events: vec![request, response, background, unauthorized],
            },
            true,
        );
        assert_eq!(result.status, "success");
        assert!(result.detail.contains("WebSocket"));
        assert!(result.suggestion.contains("调用记录"));
    }

    #[test]
    fn a_recent_web_socket_model_error_is_visible_without_the_initial_handshake() {
        let now = chrono::Utc::now().timestamp_millis();
        let result = analyze_cursor_communication(
            CursorCaptureSnapshot {
                events: vec![event(
                    now,
                    CursorCaptureStage::WebSocketInvocationCompleted,
                    Some("local_run_inference"),
                    None,
                    Some("failed"),
                )],
            },
            true,
        );
        assert_eq!(result.status, "warning");
        assert!(result.detail.contains("模型请求返回错误"));
        assert!(!result.detail.contains("握手"));
    }

    #[test]
    fn identifies_common_tun_virtual_ip_range() {
        assert!(is_common_tun_virtual_ip(
            &"198.18.0.78".parse::<IpAddr>().unwrap()
        ));
        assert!(is_common_tun_virtual_ip(
            &"198.19.255.254".parse::<IpAddr>().unwrap()
        ));
        assert!(!is_common_tun_virtual_ip(
            &"198.20.0.1".parse::<IpAddr>().unwrap()
        ));
        assert!(!is_common_tun_virtual_ip(
            &"165.154.68.243".parse::<IpAddr>().unwrap()
        ));
        assert!(!is_common_tun_virtual_ip(
            &"2001:db8::1".parse::<IpAddr>().unwrap()
        ));
    }

    #[test]
    fn authorization_root_not_found_is_a_successful_reachability_check() {
        assert_eq!(http_probe_status(404, true), "success");
        assert_eq!(http_probe_status(404, false), "info");
        assert_eq!(http_probe_status(401, false), "info");
        assert_eq!(http_probe_status(503, true), "warning");
    }

    #[test]
    fn reports_a_successful_cursor_round_trip_in_plain_language() {
        let now = chrono::Utc::now().timestamp_millis();
        let start = now - 3;
        let snapshot = CursorCaptureSnapshot {
            events: vec![
                event(
                    start,
                    CursorCaptureStage::DecryptedRequest,
                    Some("local_backend"),
                    None,
                    None,
                ),
                event(
                    start + 1,
                    CursorCaptureStage::BackendForwardStarted,
                    Some("internal_service"),
                    None,
                    None,
                ),
                event(
                    start + 2,
                    CursorCaptureStage::BackendResponse,
                    Some("internal_service"),
                    Some(200),
                    None,
                ),
                event(
                    now,
                    CursorCaptureStage::ProxyResponse,
                    Some("local_backend"),
                    Some(200),
                    None,
                ),
            ],
        };

        let result = analyze_cursor_communication(snapshot, true);

        assert_eq!(result.status, "success");
        assert!(result.detail.contains("双向通信正常"));
        for stage in [
            "接管配置",
            "CONNECT 到达",
            "TLS 握手",
            "请求解密",
            "插件后端",
            "响应返回 Cursor",
        ] {
            assert!(result.steps.iter().any(|step| step.title == stage));
        }
        assert!(result
            .steps
            .iter()
            .all(|step| !step.detail.contains("api2.cursor.sh")));
    }

    #[test]
    fn explains_cursor_401_using_the_matching_response_route() {
        let now = chrono::Utc::now().timestamp_millis();
        let cases = [
            (
                "local_backend",
                Some("cursor_upstream"),
                401,
                true,
                "Cursor 上游",
                "重新登录",
            ),
            (
                "local_backend",
                Some("internal_service"),
                401,
                true,
                "配置的上游服务",
                "授权配置",
            ),
            ("tab_direct", None, 401, true, "Cursor 上游", "重新登录"),
            (
                "local_backend",
                None,
                401,
                true,
                "暂时无法确认来源",
                "模型测试",
            ),
            (
                "local_backend",
                Some("cursor_upstream"),
                401,
                false,
                "暂时无法确认来源",
                "模型测试",
            ),
            (
                "local_backend",
                Some("cursor_upstream"),
                200,
                true,
                "暂时无法确认来源",
                "模型测试",
            ),
        ];

        for (route, backend_route, backend_status, same_request, cause, advice) in cases {
            let mut events = vec![event(
                now - 2,
                CursorCaptureStage::DecryptedRequest,
                Some(route),
                None,
                None,
            )];
            if let Some(backend_route) = backend_route {
                let mut backend = event(
                    now - 1,
                    CursorCaptureStage::BackendResponse,
                    Some(backend_route),
                    Some(backend_status),
                    None,
                );
                if !same_request {
                    backend.request_id = Some("another-request".into());
                }
                events.push(backend);
            }
            events.push(event(
                now,
                CursorCaptureStage::ProxyResponse,
                Some(route),
                Some(401),
                None,
            ));

            let result = analyze_cursor_communication(CursorCaptureSnapshot { events }, true);

            assert_eq!(result.status, "warning");
            assert!(result.detail.contains("Cursor 与软件的通信正常"));
            assert!(result.detail.contains("HTTP 401"));
            assert!(result.detail.contains(cause), "{}", result.detail);
            assert!(result.suggestion.contains(advice), "{}", result.suggestion);
        }
    }

    #[test]
    fn reports_upstream_forward_errors_after_cursor_reaches_the_software() {
        let now = chrono::Utc::now().timestamp_millis();
        let start = now - 1;
        let snapshot = CursorCaptureSnapshot {
            events: vec![
                event(
                    start,
                    CursorCaptureStage::DecryptedRequest,
                    Some("local_backend"),
                    None,
                    None,
                ),
                event(
                    now,
                    CursorCaptureStage::BackendError,
                    Some("cursor_upstream"),
                    None,
                    Some("timeout"),
                ),
            ],
        };

        let result = analyze_cursor_communication(snapshot, true);

        assert_eq!(result.status, "error");
        assert!(result.detail.contains("已被软件解密并接收"));
        assert!(result.detail.contains("连接超时"));
    }

    #[test]
    fn does_not_combine_stages_from_different_cursor_requests() {
        let now = chrono::Utc::now().timestamp_millis();
        let mut request = event(
            now - 2,
            CursorCaptureStage::DecryptedRequest,
            Some("local_backend"),
            None,
            None,
        );
        request.request_id = Some("request-a".into());
        let mut unrelated_response = event(
            now,
            CursorCaptureStage::ProxyResponse,
            Some("local_backend"),
            Some(200),
            None,
        );
        unrelated_response.request_id = Some("request-b".into());

        let result = analyze_cursor_communication(
            CursorCaptureSnapshot {
                events: vec![request, unrelated_response],
            },
            true,
        );

        assert_eq!(result.status, "warning");
        assert!(result.detail.contains("尚未观察到后端转发或响应"));
    }

    #[test]
    fn prefers_chat_failures_over_later_cursor_background_requests() {
        let now = chrono::Utc::now().timestamp_millis();
        let mut chat_request = event(
            now - 3,
            CursorCaptureStage::DecryptedRequest,
            Some("local_backend"),
            None,
            None,
        );
        chat_request.request_id = Some("chat-request".into());
        let mut chat_error = event(
            now - 2,
            CursorCaptureStage::BackendError,
            Some("cursor_upstream"),
            None,
            Some("timeout"),
        );
        chat_error.request_id = Some("chat-request".into());
        let mut background_request = event(
            now - 1,
            CursorCaptureStage::DecryptedRequest,
            Some("tab_direct"),
            None,
            None,
        );
        background_request.request_id = Some("background-request".into());
        background_request.path = Some("/auth/full_stripe_profile".into());
        let mut background_response = event(
            now,
            CursorCaptureStage::ProxyResponse,
            Some("tab_direct"),
            Some(200),
            None,
        );
        background_response.request_id = Some("background-request".into());

        let result = analyze_cursor_communication(
            CursorCaptureSnapshot {
                events: vec![
                    chat_request,
                    chat_error,
                    background_request,
                    background_response,
                ],
            },
            true,
        );

        assert_eq!(result.status, "error");
        assert!(result.detail.contains("连接超时"));
    }

    #[test]
    fn missing_recent_cursor_requests_are_not_misreported_as_failures() {
        let result =
            analyze_cursor_communication(CursorCaptureSnapshot { events: Vec::new() }, true);

        assert_eq!(result.status, "info");
        assert!(result.detail.contains("没有观察到 Cursor 请求"));
    }

    #[test]
    fn disabled_proxy_does_not_report_a_recent_old_request_as_currently_working() {
        let now = chrono::Utc::now().timestamp_millis();
        let result = analyze_cursor_communication(
            CursorCaptureSnapshot {
                events: vec![event(
                    now,
                    CursorCaptureStage::DecryptedRequest,
                    Some("local_backend"),
                    None,
                    None,
                )],
            },
            false,
        );

        assert_eq!(result.status, "info");
        assert!(result.detail.contains("服务当前未启用"));
    }
}
