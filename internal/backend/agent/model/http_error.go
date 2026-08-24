// http_error.go 负责把非 2xx HTTP 响应整理成安全、可诊断的错误。
package modeladapter

import (
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"regexp"
	"strings"

	"cursor/internal/neterrors"
)

const (
	// maxErrorBodyBytes 表示错误响应体最多读取的字节数。
	maxErrorBodyBytes           = 8192
	maxProviderErrorDetailBytes = 1200
)

// ContextWindowExceededError 表示 provider 明确拒绝了超出上下文窗口的请求。
// 它保留有限的 provider 摘要，供 forwarder 映射为客户端可识别的错误码。
type ContextWindowExceededError struct {
	StatusCode int
	Message    string
}

func (err *ContextWindowExceededError) Error() string {
	if err == nil {
		return "模型服务请求上下文超限。"
	}
	base := fmt.Sprintf("模型服务请求上下文超限（HTTP %d）", err.StatusCode)
	if detail := strings.TrimSpace(err.Message); detail != "" {
		return base + "：上游详情：" + detail
	}
	return base + "。"
}

// IsContextWindowExceeded reports whether an error originated from a provider
// context-window rejection, including errors wrapped by the forwarder.
func IsContextWindowExceeded(err error) bool {
	var target *ContextWindowExceededError
	return errors.As(err, &target)
}

// buildHTTPStatusError 消费有限响应体，保留安全的 provider 摘要，并按内容分类。
func buildHTTPStatusError(prefix string, resp *http.Response) error {
	if resp == nil {
		return errors.New("模型服务响应异常：未收到 HTTP 响应。")
	}

	limitedBody, err := io.ReadAll(io.LimitReader(resp.Body, maxErrorBodyBytes))
	if err != nil {
		return errors.New("模型服务响应读取失败：连接可能已中断，请重试。")
	}
	_ = prefix
	message, errorType := parseProviderErrorBody(limitedBody)
	if isContextWindowExceeded(resp.StatusCode, message, errorType) {
		return &ContextWindowExceededError{
			StatusCode: resp.StatusCode,
			Message:    message,
		}
	}
	base := neterrors.ModelHTTPMessage(resp.StatusCode)
	if message != "" {
		return errors.New(base + " 上游详情：" + message)
	}
	return errors.New(base)
}

type providerErrorEnvelope struct {
	Message string `json:"message"`
	Type    string `json:"type"`
	Error   *struct {
		Message string `json:"message"`
		Type    string `json:"type"`
		Code    string `json:"code"`
	} `json:"error"`
}

func parseProviderErrorBody(body []byte) (string, string) {
	text := sanitizeProviderErrorDetail(string(body))
	if len(body) == 0 {
		return "", ""
	}
	var envelope providerErrorEnvelope
	if json.Unmarshal(body, &envelope) == nil {
		message := envelope.Message
		errorType := envelope.Type
		if envelope.Error != nil {
			if strings.TrimSpace(envelope.Error.Message) != "" {
				message = envelope.Error.Message
			}
			if strings.TrimSpace(envelope.Error.Type) != "" {
				errorType = envelope.Error.Type
			}
			if strings.TrimSpace(envelope.Error.Code) != "" {
				errorType = strings.TrimSpace(errorType + " " + envelope.Error.Code)
			}
		}
		return sanitizeProviderErrorDetail(message), sanitizeProviderErrorDetail(errorType)
	}
	return text, ""
}

var providerSecretPattern = regexp.MustCompile(`(?i)(authorization|api[-_ ]?key|access[-_ ]?token|refresh[-_ ]?token)\s*[:=]\s*[^\s,;]+`)

func sanitizeProviderErrorDetail(value string) string {
	value = strings.Join(strings.Fields(strings.TrimSpace(value)), " ")
	if value == "" {
		return ""
	}
	value = neterrors.SanitizeText(value)
	value = providerSecretPattern.ReplaceAllString(value, "$1=[已隐藏]")
	if len(value) > maxProviderErrorDetailBytes {
		end := maxProviderErrorDetailBytes
		for end > 0 && (value[end]&0xc0) == 0x80 {
			end--
		}
		value = value[:end] + "..."
	}
	return value
}

func isContextWindowExceeded(statusCode int, message string, errorType string) bool {
	text := strings.ToLower(strings.TrimSpace(message + " " + errorType))
	if text == "" || (statusCode != http.StatusBadRequest && statusCode != http.StatusRequestEntityTooLarge && statusCode != http.StatusUnprocessableEntity) {
		return false
	}
	for _, keyword := range []string{
		"context window is full",
		"context_length_exceeded",
		"context length exceeded",
		"maximum context length",
		"max context",
		"too many tokens",
		"prompt is too long",
		"reduce conversation history",
	} {
		if strings.Contains(text, keyword) {
			return true
		}
	}
	return false
}
