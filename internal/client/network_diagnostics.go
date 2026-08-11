package client

import (
	"context"
	"fmt"
	"io"
	"net"
	"net/http"
	"strings"
	"time"

	"cursor/internal/neterrors"
	"cursor/internal/netproxy"
)

const networkDiagnosticTimeout = 5 * time.Second

// NetworkDiagnosticResult 定义网络检测工具的整体结果。
type NetworkDiagnosticResult struct {
	OverallStatus string                  `json:"overallStatus"`
	Summary       string                  `json:"summary"`
	CheckedAt     string                  `json:"checkedAt"`
	Items         []NetworkDiagnosticItem `json:"items"`
}

// NetworkDiagnosticItem 定义单项网络检测结果。
type NetworkDiagnosticItem struct {
	Key        string `json:"key"`
	Title      string `json:"title"`
	Status     string `json:"status"`
	Detail     string `json:"detail"`
	Suggestion string `json:"suggestion,omitempty"`
	DurationMS int64  `json:"durationMs,omitempty"`
}

// RunNetworkDiagnostics 执行常见网络问题检测。
func (s *ProxyService) RunNetworkDiagnostics() (NetworkDiagnosticResult, error) {
	items := []NetworkDiagnosticItem{
		s.checkDNS([]dnsTarget{
			{host: "cursor.vei1.com", label: neterrors.LicenseService},
			{host: "api.xai.vin", label: neterrors.ModelService},
		}),
		s.checkLocalProxy(),
		s.checkOutboundProxy(),
		checkHTTPConnectivity("cursor.vei1.com", "licenseService", "授权服务连通性检测", "https", neterrors.LicenseService),
		checkHTTPConnectivity("api.xai.vin", "modelService", "模型服务连通性检测", "https", neterrors.ModelService),
	}

	overall := "success"
	errorCount := 0
	warningCount := 0
	for _, item := range items {
		switch item.Status {
		case "error":
			errorCount++
		case "warning":
			warningCount++
		}
	}
	switch {
	case errorCount > 0:
		overall = "error"
	case warningCount > 0:
		overall = "warning"
	}

	summary := "网络检测正常"
	if errorCount > 0 {
		summary = fmt.Sprintf("%d 项异常，建议按提示排查", errorCount)
	} else if warningCount > 0 {
		summary = fmt.Sprintf("%d 项需要关注", warningCount)
	}

	return NetworkDiagnosticResult{
		OverallStatus: overall,
		Summary:       summary,
		CheckedAt:     time.Now().Format("2006-01-02 15:04:05"),
		Items:         items,
	}, nil
}

type dnsTarget struct {
	host  string
	label string
}

func (s *ProxyService) checkDNS(targets []dnsTarget) NetworkDiagnosticItem {
	start := time.Now()
	ctx, cancel := context.WithTimeout(context.Background(), networkDiagnosticTimeout)
	defer cancel()

	successes := make([]string, 0, len(targets))
	failures := make([]string, 0, len(targets))
	for _, target := range targets {
		ips, err := net.DefaultResolver.LookupHost(ctx, target.host)
		if err != nil || len(ips) == 0 {
			failures = append(failures, target.label)
			continue
		}
		successes = append(successes, target.label)
	}

	item := NetworkDiagnosticItem{
		Key:        "dns",
		Title:      "DNS 连通性检测",
		DurationMS: time.Since(start).Milliseconds(),
	}
	switch {
	case len(successes) == len(targets):
		item.Status = "success"
		item.Detail = "授权服务和模型服务地址解析正常"
	case len(successes) > 0:
		item.Status = "warning"
		item.Detail = "部分服务地址解析成功；失败项：" + strings.Join(failures, "、")
		item.Suggestion = "若后续连通性也失败，请优先检查 DNS、运营商网络或安全软件拦截。"
	default:
		item.Status = "error"
		item.Detail = "授权服务和模型服务地址均无法解析"
		item.Suggestion = "请检查本机网络、DNS 设置、防火墙，或切换网络后重新检测。"
	}
	return item
}

func (s *ProxyService) checkLocalProxy() NetworkDiagnosticItem {
	state := s.GetState()
	if state.ProxyRunning && state.BackendRunning {
		detail := "本地代理已启动"
		if state.ProxyListenAddr != "" {
			detail += "：" + state.ProxyListenAddr
		}
		if !state.CursorSettingsApplied {
			return NetworkDiagnosticItem{
				Key:        "localProxy",
				Title:      "本地代理状态检测",
				Status:     "warning",
				Detail:     detail + "，但 Cursor 配置尚未确认注入",
				Suggestion: "如 Cursor 仍无法使用，请停止后重新启动服务。",
			}
		}
		return NetworkDiagnosticItem{
			Key:    "localProxy",
			Title:  "本地代理状态检测",
			Status: "success",
			Detail: detail,
		}
	}

	parts := []string{}
	if state.BackendRunning {
		parts = append(parts, "内置后端已启动")
	} else {
		parts = append(parts, "内置后端未启动")
	}
	if state.ProxyRunning {
		parts = append(parts, "本地代理已启动")
	} else {
		parts = append(parts, "本地代理未启动")
	}
	return NetworkDiagnosticItem{
		Key:        "localProxy",
		Title:      "本地代理状态检测",
		Status:     "warning",
		Detail:     strings.Join(parts, "，"),
		Suggestion: "如需让 Cursor 走本插件，请先点击首页“启动服务”。",
	}
}

func (s *ProxyService) checkOutboundProxy() NetworkDiagnosticItem {
	status := netproxy.CurrentStatus()
	if status.Active {
		source := "系统代理"
		if status.UsingEnvProxy {
			source = "环境变量代理"
		}
		detail := source + "已启用"
		return NetworkDiagnosticItem{
			Key:    "outboundProxy",
			Title:  "出站代理状态",
			Status: "success",
			Detail: detail,
		}
	}
	if status.PACIgnored {
		return NetworkDiagnosticItem{
			Key:        "outboundProxy",
			Title:      "出站代理状态",
			Status:     "warning",
			Detail:     "检测到 PAC/自动代理，但当前工具按直连处理",
			Suggestion: "如目标域名连接失败，请改用明确的 HTTP/HTTPS 系统代理或环境变量代理。",
		}
	}
	return NetworkDiagnosticItem{
		Key:        "outboundProxy",
		Title:      "出站代理状态",
		Status:     "info",
		Detail:     "未检测到系统或环境变量代理，当前按直连访问外部网络",
		Suggestion: "直连失败时，可先确认网络环境或启用可用代理后重试。",
	}
}

func checkHTTPConnectivity(host string, key string, title string, scheme string, service string) NetworkDiagnosticItem {
	start := time.Now()
	ctx, cancel := context.WithTimeout(context.Background(), networkDiagnosticTimeout)
	defer cancel()

	scheme = strings.ToLower(strings.TrimSpace(scheme))
	if scheme == "" {
		scheme = "https"
	}
	url := scheme + "://" + host + "/"
	req, err := http.NewRequestWithContext(ctx, http.MethodHead, url, nil)
	if err != nil {
		return NetworkDiagnosticItem{
			Key:        key,
			Title:      title,
			Status:     "error",
			Detail:     "请求构造失败：服务地址配置无效",
			Suggestion: "请重启客户端后重试；持续失败请联系售后。",
			DurationMS: time.Since(start).Milliseconds(),
		}
	}
	req.Header.Set("User-Agent", "cursor-way-network-diagnostics/1.0")

	client := netproxy.NewHTTPClient(networkDiagnosticTimeout)
	resp, err := client.Do(req)
	if err != nil {
		detail := neterrors.ServiceTransportMessage(service, err)
		if detail == "" {
			detail = "网络错误（连接）：无法连接到目标服务。请检查网络、防火墙或代理设置后重试。"
		}
		return NetworkDiagnosticItem{
			Key:        key,
			Title:      title,
			Status:     "error",
			Detail:     detail,
			Suggestion: "请按错误类别检查网络、DNS、代理或安全软件；稍后重试确认远端服务是否恢复。",
			DurationMS: time.Since(start).Milliseconds(),
		}
	}
	defer resp.Body.Close()
	_, _ = io.Copy(io.Discard, io.LimitReader(resp.Body, 512))

	status := "success"
	if resp.StatusCode >= 500 {
		status = "warning"
	}
	return NetworkDiagnosticItem{
		Key:        key,
		Title:      title,
		Status:     status,
		Detail:     fmt.Sprintf("%s已响应：HTTP %d", service, resp.StatusCode),
		Suggestion: responseSuggestion(service, resp.StatusCode),
		DurationMS: time.Since(start).Milliseconds(),
	}
}

func responseSuggestion(service string, statusCode int) string {
	if statusCode >= 500 {
		return neterrors.HTTPMessage(service, statusCode)
	}
	if statusCode == http.StatusMethodNotAllowed || statusCode == http.StatusForbidden || statusCode == http.StatusUnauthorized {
		return "已连接到" + service + "，当前状态码说明网络可达；如业务仍失败，请检查授权或模型配置。"
	}
	return ""
}
