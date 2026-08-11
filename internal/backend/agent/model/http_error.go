// http_error.go 负责把非 2xx HTTP 响应整理成安全、可诊断的错误。
package modeladapter

import (
	"errors"
	"io"
	"net/http"

	"cursor/internal/neterrors"
)

const (
	// maxErrorBodyBytes 表示错误响应体最多读取的字节数。
	maxErrorBodyBytes = 8192
)

// buildHTTPStatusError 消费有限响应体，并按状态码生成不含接口细节的错误。
func buildHTTPStatusError(prefix string, resp *http.Response) error {
	if resp == nil {
		return errors.New("模型服务响应异常：未收到 HTTP 响应。")
	}

	limitedBody, err := io.ReadAll(io.LimitReader(resp.Body, maxErrorBodyBytes))
	if err != nil {
		return errors.New("模型服务响应读取失败：连接可能已中断，请重试。")
	}
	_ = limitedBody
	_ = prefix
	return errors.New(neterrors.ModelHTTPMessage(resp.StatusCode))
}
