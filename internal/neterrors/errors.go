// Package neterrors converts transport failures into concise, safe messages.
// It deliberately omits provider hostnames and request paths from user-visible
// errors while retaining a stable category and HTTP status for diagnosis.
package neterrors

import (
	"context"
	"crypto/x509"
	"errors"
	"net"
	"net/url"
	"regexp"
	"strconv"
	"strings"
)

const (
	LicenseService = "授权服务"
	ModelService   = "模型服务"
)

var (
	licenseServiceURLPattern  = regexp.MustCompile(`(?i)https?://cursor\.vei1\.com(?::\d+)?(?:/[^\s，。；]*)?`)
	modelServiceURLPattern    = regexp.MustCompile(`(?i)https?://api\.xai\.vin(?::\d+)?(?:/[^\s，。；]*)?`)
	licenseServiceHostPattern = regexp.MustCompile(`(?i)cursor\.vei1\.com`)
	modelServiceHostPattern   = regexp.MustCompile(`(?i)api\.xai\.vin`)
)

// SanitizeText removes the two private service hostnames from text that may be
// rendered by the desktop UI. The replacements are intentionally generic.
func SanitizeText(text string) string {
	text = strings.TrimSpace(text)
	if text == "" {
		return ""
	}
	text = licenseServiceURLPattern.ReplaceAllString(text, LicenseService)
	text = modelServiceURLPattern.ReplaceAllString(text, ModelService)
	text = licenseServiceHostPattern.ReplaceAllString(text, LicenseService+"地址")
	text = modelServiceHostPattern.ReplaceAllString(text, ModelService+"地址")
	return text
}

// TransportMessage returns a categorized message for a network/transport
// error. Non-network errors return an empty string so callers can preserve
// domain-specific messages such as invalid card credentials.
func TransportMessage(err error) string {
	if err == nil {
		return ""
	}
	if errors.Is(err, context.DeadlineExceeded) || containsAny(err.Error(),
		"context deadline exceeded", "client.timeout exceeded", "i/o timeout", "deadline exceeded", "timed out") {
		return "网络错误（超时）：服务端未在规定时间内响应。请检查网络或代理后重试。"
	}
	var certErr x509.CertificateInvalidError
	if errors.As(err, &certErr) || containsAny(err.Error(), "x509:", "certificate", "tls:", "handshake failure", "unknown authority") {
		return "网络错误（安全连接）：证书或 TLS 握手异常。请检查系统时间、代理证书和安全软件拦截。"
	}
	if containsAny(err.Error(), "proxyconnect", "proxy error", "407 proxy", "socks") {
		return "网络错误（代理）：代理服务器不可用或拒绝请求。请检查系统代理和环境变量代理配置。"
	}
	if containsAny(err.Error(), "no such host", "server misbehaving", "temporary failure in name resolution", "name or service not known", "nodename nor servname") {
		return "网络错误（DNS）：无法解析服务地址。请检查本机 DNS、网络或防火墙设置。"
	}
	var netErr *net.OpError
	var urlErr *url.Error
	if errors.As(err, &netErr) || errors.As(err, &urlErr) || containsAny(err.Error(),
		"connection refused", "connection reset", "network is unreachable", "no route to host", "broken pipe", "eof") {
		return "网络错误（连接）：无法连接到目标服务。请检查网络、防火墙或代理设置后重试。"
	}
	return ""
}

// ServiceTransportMessage adds the affected service to the transport category
// so a support engineer can identify the failing dependency at a glance.
func ServiceTransportMessage(service string, err error) string {
	message := TransportMessage(err)
	if message == "" {
		return ""
	}
	if service == "" {
		return message
	}
	return service + message
}

// HTTPMessage describes an HTTP failure without exposing the service URL.
func HTTPMessage(service string, statusCode int) string {
	if service == "" {
		service = "远端服务"
	}
	switch statusCode {
	case 429:
		return service + "请求过于频繁（HTTP 429）：请等待片刻后重试。"
	case 502:
		return service + "上游网关异常（HTTP 502）：请求未能正常转发，请稍后重试。"
	case 503:
		return service + "暂时不可用（HTTP 503）：服务可能正在维护或过载，请稍后重试。"
	case 504:
		return service + "上游响应超时（HTTP 504）：网关未在时限内收到响应，请稍后重试。"
	case 500, 501, 505:
		return service + "暂时异常（HTTP " + strconv.Itoa(statusCode) + "）：请稍后重试；持续失败请联系售后。"
	default:
		if statusCode >= 500 && statusCode < 600 {
			return service + "暂时异常（HTTP " + strconv.Itoa(statusCode) + "）：请稍后重试；持续失败请联系售后。"
		}
		return service + "返回异常（HTTP " + strconv.Itoa(statusCode) + "）。"
	}
}

// ModelHTTPMessage maps model-provider HTTP statuses to actionable categories
// without rendering provider response bodies, URLs, or endpoint paths.
func ModelHTTPMessage(statusCode int) string {
	switch statusCode {
	case 400:
		return "模型服务拒绝请求（HTTP 400）：模型参数或接口协议不兼容，请检查模型配置。"
	case 401:
		return "模型服务身份验证失败（HTTP 401）：授权凭据无效或已过期。"
	case 403:
		return "模型服务拒绝访问（HTTP 403）：当前授权无此模型或接口权限。"
	case 404:
		return "模型服务目标不可用（HTTP 404）：模型名称或接口配置不匹配。"
	case 408:
		return "模型服务请求超时（HTTP 408）：服务端未在时限内处理完成。"
	case 409:
		return "模型服务请求冲突（HTTP 409）：当前请求状态不允许执行，请稍后重试。"
	case 413:
		return "模型服务请求过大（HTTP 413）：上下文或请求内容超过服务限制。"
	case 422:
		return "模型服务参数校验失败（HTTP 422）：请求参数与当前模型不兼容。"
	case 429:
		return "模型服务限流（HTTP 429）：请求过于频繁或上游额度受限，请稍后重试。"
	default:
		return HTTPMessage(ModelService, statusCode)
	}
}

func containsAny(text string, needles ...string) bool {
	text = strings.ToLower(text)
	for _, needle := range needles {
		if strings.Contains(text, needle) {
			return true
		}
	}
	return false
}
