// retry.go 保留 provider HTTP 请求入口的历史命名；provider 错误交给客户端重连链路处理。
package modeladapter

import (
	"context"
	"errors"
	"net/http"

	"cursor/internal/neterrors"
	"cursor/internal/netproxy"
)

// DoProviderRequestWithRetry 保留旧入口名；本地模式不在服务端重试 provider 请求。
func DoProviderRequestWithRetry(
	ctx context.Context,
	client *http.Client,
	provider string,
	requestID string,
	modelCallID string,
	buildRequest func(context.Context) (*http.Request, error),
) (*http.Response, error) {
	return doProviderRequestWithRetry(ctx, client, provider, requestID, modelCallID, buildRequest)
}

func doProviderRequestWithRetry(
	ctx context.Context,
	client *http.Client,
	provider string,
	requestID string,
	modelCallID string,
	buildRequest func(context.Context) (*http.Request, error),
) (*http.Response, error) {
	if client == nil {
		client = netproxy.NewHTTPClient(0)
	}
	httpReq, err := buildRequest(ctx)
	if err != nil {
		return nil, errors.New("模型请求构造失败：模型服务地址或请求参数无效。")
	}
	resp, err := client.Do(httpReq)
	if err != nil {
		if resp != nil && resp.Body != nil {
			_ = resp.Body.Close()
		}
		if message := neterrors.ServiceTransportMessage(neterrors.ModelService, err); message != "" {
			return nil, errors.New(message)
		}
		return nil, errors.New("模型服务请求失败：未收到有效响应，请检查网络后重试。")
	}
	return resp, nil
}

// ProviderRetryAttemptSummary 返回空值；provider 请求不再有服务端内部重试摘要。
func ProviderRetryAttemptSummary(resp *http.Response) string {
	return ""
}
