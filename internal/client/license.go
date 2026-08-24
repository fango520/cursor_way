package client

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"time"

	"cursor/internal/appdata"
	serverconfig "cursor/internal/backend/server/config"
	"cursor/internal/buildinfo"
	"cursor/internal/cursor"
	"cursor/internal/historymetrics"
	"cursor/internal/logger"
	"cursor/internal/modelchannel"
	"cursor/internal/securekeys"
)

const (
	licenseAPIBaseURL        = "https://cursor.vei1.com/api/cursor/v1"
	licenseSignSecretEnvName = "CURSOR_WAY_SIGN_SECRET"
	licenseSignSecretDefault = "KiroManager@2024#Exchange!Key"
	licenseStateFileName     = "license.json"
	licenseCodeInvalidToken  = "1006"
	licenseCodeNotLoggedIn   = "1010"
	licenseCodeQuotaExceeded = "1011"
	usageSyncPageSize        = 100
	usageSyncMaxBatches      = 500
)

var (
	errInvalidLicenseToken  = errors.New("license_token 无效")
	errLicenseNotLoggedIn   = errors.New("激活码当前未登录")
	errLicenseQuotaExceeded = errors.New("卡密已超额，请重新购买新卡密")
)

// LicenseActionRequest 定义了当前模块中的 LicenseActionRequest 类型。
type LicenseActionRequest struct {
	Host       string `json:"host"`
	Code       string `json:"code"`
	DeviceID   string `json:"deviceId"`
	DeviceMeta string `json:"deviceMeta"`
}

// LicenseSyncRequest 定义授权同步请求。前端通常无需传参，后端会读取本地 license_token。
type LicenseSyncRequest struct {
	LicenseToken string `json:"licenseToken"`
	DeviceID     string `json:"deviceId"`
	RefreshUsage bool   `json:"refreshUsage"`
}

// LicenseModelGroupSelectRequest 定义远程授权模型分组切换请求。
type LicenseModelGroupSelectRequest struct {
	GroupID string `json:"groupId"`
}

// LicenseSwitchDeviceRequest 定义了当前模块中的 LicenseSwitchDeviceRequest 类型。
type LicenseSwitchDeviceRequest struct {
	Host         string `json:"host"`
	Code         string `json:"code"`
	FromDeviceID string `json:"fromDeviceId"`
	ToDeviceID   string `json:"toDeviceId"`
	Remark       string `json:"remark"`
}

// LicenseAPIResult 定义了当前模块中的 LicenseAPIResult 类型。
type LicenseAPIResult struct {
	Code    string         `json:"code"`
	Message string         `json:"message"`
	Data    map[string]any `json:"data,omitempty"`
}

// UsageRecordsRequest 定义了当前模块中的 UsageRecordsRequest 类型。
type UsageRecordsRequest struct {
	LicenseToken   string `json:"licenseToken"`
	Host           string `json:"host"`
	Code           string `json:"code"`
	Page           int    `json:"page"`
	PageSize       int    `json:"pageSize"`
	StartTime      string `json:"startTime"`
	EndTime        string `json:"endTime"`
	RequestID      string `json:"requestId"`
	ConversationID string `json:"conversationId"`
	RuntimeModelID string `json:"runtimeModelId"`
}

// UsageRecord 定义了当前模块中的 UsageRecord 类型。
type UsageRecord struct {
	EventID          string  `json:"eventId,omitempty"`
	ChangeSeq        int64   `json:"changeSeq,omitempty"`
	RecordVersion    int     `json:"recordVersion,omitempty"`
	Op               string  `json:"op,omitempty"`
	CreatedAt        string  `json:"createdAt"`
	UpdatedAt        string  `json:"updatedAt,omitempty"`
	Kind             string  `json:"kind"`
	Status           string  `json:"status,omitempty"`
	Provider         string  `json:"provider,omitempty"`
	RuntimeModelID   string  `json:"runtimeModelId,omitempty"`
	RequestID        string  `json:"requestId"`
	ModelCallID      string  `json:"modelCallId,omitempty"`
	ConversationID   string  `json:"conversationId,omitempty"`
	InputTokens      int64   `json:"inputTokens"`
	OutputTokens     int64   `json:"outputTokens"`
	CacheReadTokens  int64   `json:"cacheReadTokens"`
	CacheWriteTokens int64   `json:"cacheWriteTokens"`
	TotalTokens      int64   `json:"totalTokens"`
	TotalCost        float64 `json:"totalCost"`
	DurationMS       int64   `json:"durationMs"`
	UsagePresent     bool    `json:"usagePresent"`
}

// UnmarshalJSON accepts the snake_case payload used by the PHP API and the
// camelCase shape used by the Wails binding/frontend.
func (record *UsageRecord) UnmarshalJSON(data []byte) error {
	var raw map[string]json.RawMessage
	if err := json.Unmarshal(data, &raw); err != nil {
		return err
	}
	record.CreatedAt = remoteString(raw, "createdAt", "created_at")
	record.EventID = remoteString(raw, "eventId", "event_id")
	record.ChangeSeq = remoteInt64(raw, "changeSeq", "change_seq")
	record.RecordVersion = int(remoteInt64(raw, "recordVersion", "record_version"))
	record.Op = remoteString(raw, "op")
	record.UpdatedAt = remoteString(raw, "updatedAt", "updated_at")
	record.Kind = remoteString(raw, "kind", "event_kind")
	record.Status = remoteString(raw, "status")
	record.Provider = remoteString(raw, "provider")
	record.RuntimeModelID = remoteString(raw, "runtimeModelID", "runtime_model_id", "model")
	record.RequestID = remoteString(raw, "requestID", "request_id")
	record.ModelCallID = remoteString(raw, "modelCallID", "model_call_id")
	record.ConversationID = remoteString(raw, "conversationID", "conversation_id")
	record.InputTokens = remoteInt64(raw, "inputTokens", "input_tokens")
	record.OutputTokens = remoteInt64(raw, "outputTokens", "output_tokens")
	record.CacheReadTokens = remoteInt64(raw, "cacheReadTokens", "cache_read_tokens")
	record.CacheWriteTokens = remoteInt64(raw, "cacheWriteTokens", "cache_write_tokens")
	record.TotalTokens = canonicalUsageTotalTokens(record.InputTokens, record.OutputTokens, record.CacheReadTokens, record.CacheWriteTokens)
	record.TotalCost = remoteFloat64(raw, "totalCost", "total_cost")
	record.DurationMS = remoteInt64(raw, "durationMs", "duration_ms")
	record.UsagePresent = remoteBool(raw, "usagePresent", "usage_present")
	return nil
}

func remoteString(raw map[string]json.RawMessage, keys ...string) string {
	for _, key := range keys {
		if value, ok := raw[key]; ok {
			var text string
			if json.Unmarshal(value, &text) == nil && strings.TrimSpace(text) != "" {
				return strings.TrimSpace(text)
			}
		}
	}
	return ""
}

func remoteInt64(raw map[string]json.RawMessage, keys ...string) int64 {
	for _, key := range keys {
		if value, ok := raw[key]; ok {
			var number int64
			if json.Unmarshal(value, &number) == nil {
				return number
			}
			var text string
			if json.Unmarshal(value, &text) == nil {
				parsed, _ := strconv.ParseInt(strings.TrimSpace(text), 10, 64)
				return parsed
			}
		}
	}
	return 0
}

func remoteFloat64(raw map[string]json.RawMessage, keys ...string) float64 {
	for _, key := range keys {
		if value, ok := raw[key]; ok {
			var number float64
			if json.Unmarshal(value, &number) == nil {
				return number
			}
			var text string
			if json.Unmarshal(value, &text) == nil {
				parsed, _ := strconv.ParseFloat(strings.TrimSpace(text), 64)
				return parsed
			}
		}
	}
	return 0
}

func remoteBool(raw map[string]json.RawMessage, keys ...string) bool {
	for _, key := range keys {
		if value, ok := raw[key]; ok {
			var result bool
			if json.Unmarshal(value, &result) == nil {
				return result
			}
			var text string
			if json.Unmarshal(value, &text) == nil {
				return strings.EqualFold(strings.TrimSpace(text), "true") || strings.TrimSpace(text) == "1"
			}
		}
	}
	return false
}

type UsageRecordsSummary struct {
	Available        bool    `json:"available"`
	RequestCount     int64   `json:"requestCount"`
	InputTokens      int64   `json:"inputTokens"`
	OutputTokens     int64   `json:"outputTokens"`
	CacheReadTokens  int64   `json:"cacheReadTokens"`
	CacheWriteTokens int64   `json:"cacheWriteTokens"`
	TotalTokens      int64   `json:"totalTokens"`
	CacheHitRate     float64 `json:"cacheHitRate"`
	TotalCost        float64 `json:"totalCost"`
}

func (summary *UsageRecordsSummary) UnmarshalJSON(data []byte) error {
	var raw map[string]json.RawMessage
	if err := json.Unmarshal(data, &raw); err != nil {
		return err
	}
	summary.Available = remoteBool(raw, "available")
	summary.RequestCount = remoteInt64(raw, "requestCount", "request_count")
	summary.InputTokens = remoteInt64(raw, "inputTokens", "input_tokens")
	summary.OutputTokens = remoteInt64(raw, "outputTokens", "output_tokens")
	summary.CacheReadTokens = remoteInt64(raw, "cacheReadTokens", "cache_read_tokens")
	summary.CacheWriteTokens = remoteInt64(raw, "cacheWriteTokens", "cache_write_tokens")
	summary.TotalTokens = canonicalUsageTotalTokens(summary.InputTokens, summary.OutputTokens, summary.CacheReadTokens, summary.CacheWriteTokens)
	summary.CacheHitRate = remoteFloat64(raw, "cacheHitRate", "cache_hit_rate")
	summary.TotalCost = remoteFloat64(raw, "totalCost", "total_cost")
	return nil
}

// UsageRecordsData 定义了当前模块中的 UsageRecordsData 类型。
type UsageRecordsData struct {
	Items    []UsageRecord       `json:"items"`
	Total    int                 `json:"total"`
	Page     int                 `json:"page"`
	PageSize int                 `json:"pageSize"`
	Summary  UsageRecordsSummary `json:"summary"`
}

// UsageRecordsResult 定义了当前模块中的 UsageRecordsResult 类型。
type UsageRecordsResult struct {
	Code    string                          `json:"code"`
	Message string                          `json:"message"`
	Data    historymetrics.UsageRecordsData `json:"data"`
}

type cursorLicenseState struct {
	ProtocolVersion           int            `json:"protocol_version"`
	LicenseToken              string         `json:"license_token"`
	UsageCacheToken           string         `json:"usage_cache_token,omitempty"`
	AccessToken               string         `json:"access_token,omitempty"`
	AccessTokenExpiresAt      string         `json:"access_token_expires_at,omitempty"`
	RefreshToken              string         `json:"refresh_token,omitempty"`
	RefreshTokenExpiresAt     string         `json:"refresh_token_expires_at,omitempty"`
	DeviceID                  string         `json:"device_id,omitempty"`
	DevicePublicKey           string         `json:"device_public_key,omitempty"`
	DevicePrivateKeyEncrypted string         `json:"device_private_key_encrypted,omitempty"`
	ResponseSigningKeyID      string         `json:"response_signing_key_id,omitempty"`
	LicenseCode               string         `json:"license_code,omitempty"`
	LicenseCodeMasked         string         `json:"license_code_masked"`
	Status                    string         `json:"status"`
	ExpiresAt                 string         `json:"expires_at"`
	PollInterval              int            `json:"poll_interval_seconds"`
	SelectedGroupID           string         `json:"selected_model_group_id"`
	Data                      map[string]any `json:"data"`
	SyncedAt                  string         `json:"synced_at"`
}

type licenseServerResponse struct {
	Code any    `json:"code"`
	Msg  string `json:"msg"`
	Data any    `json:"data"`
}

type remoteModelGroup struct {
	GroupID         string              `json:"group_id"`
	GroupName       string              `json:"group_name"`
	Provider        string              `json:"provider"`
	BaseURL         string              `json:"base_url"`
	APIKey          string              `json:"api_key"`
	APIKeyEncrypted string              `json:"api_key_encrypted"`
	EncryptedAPIKey string              `json:"encrypted_api_key"`
	OpenAIEndpoint  string              `json:"openai_endpoint"`
	Models          []remoteModelConfig `json:"models"`
}

type remoteModelConfig struct {
	DisplayName          string  `json:"display_name"`
	ModelID              string  `json:"model_id"`
	Multiplier           float64 `json:"multiplier"`
	ContextWindowTokens  int     `json:"context_window_tokens"`
	MaxCompletionTokens  int     `json:"max_completion_tokens"`
	AnthropicMaxTokens   int     `json:"anthropic_max_tokens"`
	ThinkingBudgetTokens int     `json:"thinking_budget_tokens"`
}

type remoteUsageRecord struct {
	EventID          string  `json:"event_id"`
	ChangeSeq        int64   `json:"change_seq"`
	RecordVersion    int     `json:"record_version"`
	Op               string  `json:"op"`
	CreatedAt        string  `json:"created_at"`
	UpdatedAt        string  `json:"updated_at"`
	Kind             string  `json:"kind"`
	Status           string  `json:"status"`
	Provider         string  `json:"provider"`
	RuntimeModelID   string  `json:"runtime_model_id"`
	RequestID        string  `json:"request_id"`
	ModelCallID      string  `json:"model_call_id"`
	ConversationID   string  `json:"conversation_id"`
	InputTokens      int64   `json:"input_tokens"`
	OutputTokens     int64   `json:"output_tokens"`
	CacheReadTokens  int64   `json:"cache_read_tokens"`
	CacheWriteTokens int64   `json:"cache_write_tokens"`
	TotalTokens      int64   `json:"total_tokens"`
	TotalCost        float64 `json:"total_cost"`
	UsagePresent     bool    `json:"usage_present"`
}

type remoteUsageSync struct {
	Mode          string `json:"mode"`
	SnapshotID    string `json:"snapshot_id"`
	FromSeq       int64  `json:"from_seq"`
	ToSeq         int64  `json:"to_seq"`
	ServerMaxSeq  int64  `json:"server_max_seq"`
	DeltaCount    int    `json:"delta_count"`
	HasMore       bool   `json:"has_more"`
	ResetRequired bool   `json:"reset_required"`
	ResetReason   string `json:"reset_reason"`
}

type remoteUsageRecordsPage struct {
	Items    []remoteUsageRecord `json:"items"`
	Total    int                 `json:"total"`
	Page     int                 `json:"page"`
	PageSize int                 `json:"page_size"`
	Summary  UsageRecordsSummary `json:"summary"`
	Sync     remoteUsageSync     `json:"sync"`
}

// ActivateLicense 调用 cursor 授权服务器激活卡密，并落盘远程模型配置。
func (s *ProxyService) ActivateLicense(req LicenseActionRequest) (LicenseAPIResult, error) {
	code := strings.TrimSpace(req.Code)
	if code == "" {
		return LicenseAPIResult{}, errors.New("请输入授权凭证")
	}
	logger.Infof("license activation requested code=%s", maskLicenseCode(code))
	deviceID := strings.TrimSpace(req.DeviceID)
	if deviceID == "" {
		var err error
		deviceID, err = cursor.GetDeviceID()
		if err != nil {
			return LicenseAPIResult{}, err
		}
	}
	appVersion := appVersion()
	platform := runtime.GOOS
	state, _ := loadCursorLicenseState()
	if _, err := ensureLicenseDeviceIdentity(&state, deviceID); err != nil {
		return LicenseAPIResult{}, err
	}
	if err := saveCursorLicenseState(state); err != nil {
		return LicenseAPIResult{}, err
	}
	payload := map[string]any{
		"license_code":      code,
		"device_id":         deviceID,
		"app_version":       appVersion,
		"platform":          platform,
		"device_public_key": state.DevicePublicKey,
	}
	data, err := s.callLicenseV2API(
		context.Background(), state, "/license/activate", payload, "",
		code, deviceID, appVersion, platform, state.DevicePublicKey,
	)
	if err != nil {
		if isLicenseQuotaExceededError(err) {
			quotaData := licenseQuotaExceededResponseData(err)
			if quotaData != nil {
				quotaData["license_code"] = code
				result, quotaErr := s.quotaExceededLicenseResult("", false, quotaData)
				if quotaErr != nil {
					logger.Errorf("license activation quota state update failed code=%s err=%v", maskLicenseCode(code), quotaErr)
					return LicenseAPIResult{}, quotaErr
				}
				logger.Infof("license activation loaded quota-exceeded response code=%s usage=%t", maskLicenseCode(code), quotaData["usage"] != nil)
				return result, nil
			}
			state, _ := loadCursorLicenseState()
			if strings.TrimSpace(state.LicenseCode) != "" && strings.TrimSpace(state.LicenseCode) == code {
				result, quotaErr := s.quotaExceededLicenseResult(state.LicenseToken, false)
				if quotaErr != nil {
					logger.Errorf("license activation quota state update failed code=%s err=%v", maskLicenseCode(code), quotaErr)
					return LicenseAPIResult{}, quotaErr
				}
				logger.Infof("license activation retained quota-exceeded state code=%s", maskLicenseCode(code))
				return result, nil
			}
		}
		logger.Errorf("license activation failed code=%s err=%v", maskLicenseCode(code), err)
		return LicenseAPIResult{}, err
	}
	if strings.TrimSpace(stringFromMap(data, "access_token")) == "" || strings.TrimSpace(stringFromMap(data, "refresh_token")) == "" {
		err := errors.New("授权服务器未返回完整的 v2 双 token")
		logger.Errorf("license activation failed code=%s err=%v", maskLicenseCode(code), err)
		return LicenseAPIResult{}, err
	}
	if strings.TrimSpace(stringFromMap(data, "license_code_masked")) == "" {
		data["license_code_masked"] = maskActivationCode(code)
	}
	data["license_code"] = code
	if err := s.applyRemoteLicenseData(data); err != nil {
		logger.Errorf("license activation apply failed code=%s err=%v", maskLicenseCode(code), err)
		return LicenseAPIResult{}, err
	}
	if err := s.refreshUsageCacheFromRemoteState(data); err != nil {
		logger.Infof("usage cache seed skipped code=%s err=%v", maskLicenseCode(code), err)
	}
	logger.Infof(
		"license activation completed status=%s model_groups=%d models=%d usage=%t",
		stringFromMap(data, "status"),
		remoteModelGroupCount(data),
		remoteModelCount(data),
		data["usage"] != nil,
	)
	return licenseResult("1", "success", publicLicenseData(data)), nil
}

// SyncLicense 同步本地授权状态、用量和远程模型配置。
func (s *ProxyService) SyncLicense(req LicenseSyncRequest) (LicenseAPIResult, error) {
	logger.Infof("license sync requested source=%s", func() string {
		if strings.TrimSpace(req.LicenseToken) == "" {
			return "persisted_state"
		}
		return "client_state"
	}())
	state, _ := loadCursorLicenseState()
	token := strings.TrimSpace(state.AccessToken)
	if token == "" {
		token = strings.TrimSpace(state.LicenseToken)
	}
	if isNilLikeString(token) {
		_ = s.clearRemoteLicenseState()
		token = ""
	}
	if token == "" {
		return LicenseAPIResult{}, errors.New("请先激活授权")
	}
	deviceID := strings.TrimSpace(state.DeviceID)
	if deviceID == "" {
		var err error
		deviceID, err = cursor.GetDeviceID()
		if err != nil {
			return LicenseAPIResult{}, err
		}
	}
	appVersion := appVersion()
	platform := runtime.GOOS
	if licenseTokenExpirySoon(state.AccessTokenExpiresAt, 120*time.Second) {
		refreshed, refreshErr := s.refreshLicenseV2(context.Background(), state)
		if refreshErr != nil {
			if shouldRetainQuotaExceededState(state, refreshErr) {
				result, quotaErr := s.quotaExceededLicenseResult(token, req.RefreshUsage, licenseQuotaExceededResponseData(refreshErr))
				if quotaErr != nil {
					return LicenseAPIResult{}, quotaErr
				}
				logger.Infof("license token refresh retained quota-exceeded state err=%v", refreshErr)
				return result, nil
			}
			logger.Errorf("license token refresh failed err=%v", refreshErr)
			return LicenseAPIResult{}, refreshErr
		}
		state = refreshed
		token = state.AccessToken
	}
	syncRequest := func() (map[string]any, error) {
		payload := map[string]any{
			"access_token":  token,
			"license_token": token,
			"device_id":     deviceID,
			"app_version":   appVersion,
			"platform":      platform,
		}
		return s.callLicenseV2API(context.Background(), state, "/license/sync", payload, token, token, deviceID, appVersion, platform)
	}
	data, err := syncRequest()
	if licenseErrorCode(err) == "1021" {
		refreshed, refreshErr := s.refreshLicenseV2(context.Background(), state)
		if refreshErr == nil {
			state = refreshed
			token = state.AccessToken
			data, err = syncRequest()
		} else {
			err = refreshErr
		}
	}
	if err != nil {
		if shouldRetainQuotaExceededState(state, err) {
			result, quotaErr := s.quotaExceededLicenseResult(token, req.RefreshUsage, data)
			if quotaErr != nil {
				logger.Errorf("license sync quota state update failed err=%v", quotaErr)
				return LicenseAPIResult{}, quotaErr
			}
			logger.Infof("license sync retained quota-exceeded state err=%v", err)
			return result, nil
		} else if isInactiveLicenseSessionError(err) {
			_ = s.clearRemoteLicenseState()
		}
		logger.Errorf("license sync failed err=%v", err)
		return LicenseAPIResult{}, err
	}
	if strings.TrimSpace(stringFromMap(data, "license_token")) == "" {
		data["license_token"] = token
	}
	if strings.TrimSpace(stringFromMap(data, "license_code")) == "" && strings.TrimSpace(state.LicenseCode) != "" {
		data["license_code"] = strings.TrimSpace(state.LicenseCode)
	}
	if strings.TrimSpace(stringFromMap(data, "license_code_masked")) == "" && strings.TrimSpace(state.LicenseCodeMasked) != "" {
		data["license_code_masked"] = strings.TrimSpace(state.LicenseCodeMasked)
	}
	if err := s.applyRemoteLicenseData(data); err != nil {
		logger.Errorf("license sync apply failed err=%v", err)
		return LicenseAPIResult{}, err
	}
	if req.RefreshUsage {
		if err := s.refreshUsageCacheFromRemoteState(data); err != nil {
			logger.Infof("usage cache refresh skipped err=%v", err)
		}
	} else if err := s.ensureUsageCacheFromRemoteState(data); err != nil {
		logger.Infof("usage cache seed skipped err=%v", err)
	}
	logger.Infof("license sync completed status=%s model_groups=%d usage=%t", stringFromMap(data, "status"), remoteModelGroupCount(data), data["usage"] != nil)
	return licenseResult("1", "success", publicLicenseData(data)), nil
}

// SelectLicenseModelGroup 保留旧绑定兼容；当前版本始终加载全部授权模型。
func (s *ProxyService) SelectLicenseModelGroup(req LicenseModelGroupSelectRequest) (LicenseAPIResult, error) {
	groupID := strings.TrimSpace(req.GroupID)
	if groupID == "" {
		return LicenseAPIResult{}, errors.New("请选择模型分组")
	}
	state, err := loadCursorLicenseState()
	if err != nil {
		return LicenseAPIResult{}, err
	}
	if isNilLikeString(state.LicenseToken) || strings.TrimSpace(state.LicenseToken) == "" {
		return LicenseAPIResult{}, errors.New("请先激活授权")
	}
	if !strings.EqualFold(strings.TrimSpace(state.Status), "active") {
		return LicenseAPIResult{}, errors.New("授权状态不可用")
	}
	if state.Data == nil {
		return LicenseAPIResult{}, errors.New("本地未缓存授权模型分组，请先同步授权")
	}
	adapters, ok, err := modelAdaptersFromLicenseData(state.Data, "")
	if err != nil {
		return LicenseAPIResult{}, err
	}
	if !ok {
		return LicenseAPIResult{}, errors.New("授权服务器未返回可用模型配置")
	}
	if err := s.saveSelectedLicenseGroupConfig(adapters); err != nil {
		return LicenseAPIResult{}, err
	}
	state.SelectedGroupID = ""
	delete(state.Data, "selected_model_group_id")
	state.SyncedAt = time.Now().Format(time.RFC3339)
	if err := saveCursorLicenseState(state); err != nil {
		return LicenseAPIResult{}, err
	}
	data := publicLicenseData(state.Data)
	return licenseResult("1", "success", data), nil
}

func isInvalidLicenseTokenError(err error) bool {
	if err == nil {
		return false
	}
	return errors.Is(err, errInvalidLicenseToken) || strings.Contains(err.Error(), errInvalidLicenseToken.Error())
}

func isInactiveLicenseSessionError(err error) bool {
	return isInvalidLicenseTokenError(err) || errors.Is(err, errLicenseNotLoggedIn) || strings.Contains(err.Error(), errLicenseNotLoggedIn.Error())
}

func isLicenseQuotaExceededError(err error) bool {
	if err == nil {
		return false
	}
	return errors.Is(err, errLicenseQuotaExceeded) || strings.Contains(err.Error(), errLicenseQuotaExceeded.Error())
}

func (s *ProxyService) ensureActiveLicenseForService() error {
	state, err := loadCursorLicenseState()
	if err != nil {
		return fmt.Errorf("读取本地授权状态失败: %w", err)
	}
	if activeLicenseStateIsFresh(state, time.Now()) {
		adapters, ok, adapterErr := modelAdaptersFromLicenseData(state.Data, "")
		if adapterErr != nil {
			return fmt.Errorf("恢复本地授权模型失败: %w", adapterErr)
		}
		if !ok {
			return errors.New("本地未缓存授权模型，请刷新授权后重试")
		}
		if saveErr := s.saveSelectedLicenseGroupConfig(adapters); saveErr != nil {
			return fmt.Errorf("更新本地授权模型失败: %w", saveErr)
		}
		logger.Infof("license check reused recent sync synced_at=%s poll_interval_seconds=%d", state.SyncedAt, state.PollInterval)
		return nil
	}

	result, err := s.SyncLicense(LicenseSyncRequest{})
	if err != nil {
		return fmt.Errorf("授权校验失败: %w", err)
	}
	state, _ = loadCursorLicenseState()
	token := stringFromMap(result.Data, "license_token")
	if token == "" {
		token = strings.TrimSpace(state.LicenseToken)
	}
	if isNilLikeString(token) {
		_ = s.clearRemoteLicenseState()
		return errors.New("请先激活授权")
	}
	status := stringFromMap(result.Data, "status")
	if status == "" {
		status = strings.TrimSpace(state.Status)
	}
	if token == "" {
		return errors.New("请先激活授权")
	}
	if !strings.EqualFold(status, "active") {
		if strings.EqualFold(status, "quota_exceeded") {
			return errLicenseQuotaExceeded
		}
		if status == "" {
			status = "未激活"
		}
		return fmt.Errorf("授权状态不可用: %s", status)
	}
	return nil
}

func activeLicenseStateIsFresh(state cursorLicenseState, now time.Time) bool {
	token := strings.TrimSpace(state.AccessToken)
	if token == "" {
		token = strings.TrimSpace(state.LicenseToken)
	}
	if token == "" || isNilLikeString(token) || !strings.EqualFold(strings.TrimSpace(state.Status), "active") {
		return false
	}
	if licenseTokenExpirySoon(state.AccessTokenExpiresAt, 120*time.Second) {
		return false
	}
	syncedAt, err := time.Parse(time.RFC3339, strings.TrimSpace(state.SyncedAt))
	if err != nil {
		return false
	}
	maxAge := time.Duration(state.PollInterval) * time.Second
	if maxAge < time.Minute {
		maxAge = time.Minute
	}
	if maxAge > 5*time.Minute {
		maxAge = 5 * time.Minute
	}
	age := now.Sub(syncedAt)
	return age >= -30*time.Second && age < maxAge
}

// BindLicenseDevice 保留旧绑定接口兼容。
func (s *ProxyService) BindLicenseDevice(req LicenseActionRequest) (LicenseAPIResult, error) {
	return s.ActivateLicense(req)
}

// DeactivateLicense releases the remote in-use state, then clears local authorization.
// The server-side device binding remains available for a future reactivation.
func (s *ProxyService) DeactivateLicense() (LicenseAPIResult, error) {
	return s.deactivateLicense(context.Background())
}

func (s *ProxyService) deactivateLicense(ctx context.Context) (LicenseAPIResult, error) {
	state, err := loadCursorLicenseState()
	if err != nil {
		return LicenseAPIResult{}, err
	}
	token := strings.TrimSpace(state.AccessToken)
	if token == "" {
		token = strings.TrimSpace(state.LicenseToken)
	}
	if isNilLikeString(token) || token == "" {
		if err := s.clearRemoteLicenseState(); err != nil {
			return LicenseAPIResult{}, err
		}
		return licenseResult("1", "success", map[string]any{"status": "inactive"}), nil
	}
	deviceID := strings.TrimSpace(state.DeviceID)
	if deviceID == "" {
		deviceID, err = cursor.GetDeviceID()
		if err != nil {
			return LicenseAPIResult{}, err
		}
	}
	if strings.TrimSpace(state.DevicePrivateKeyEncrypted) == "" {
		code := strings.TrimSpace(state.LicenseCode)
		if code == "" {
			return LicenseAPIResult{}, errors.New("本地授权缺少设备私钥，请重新激活后再退出")
		}
		logger.Infof("license logout restoring v2 device identity code=%s", maskLicenseCode(code))
		if _, activateErr := s.ActivateLicense(LicenseActionRequest{Code: code, DeviceID: deviceID}); activateErr != nil {
			return LicenseAPIResult{}, fmt.Errorf("退出前恢复设备授权失败: %w", activateErr)
		}
		state, err = loadCursorLicenseState()
		if err != nil {
			return LicenseAPIResult{}, err
		}
		token = strings.TrimSpace(state.AccessToken)
		if token == "" {
			return LicenseAPIResult{}, errors.New("退出前恢复设备授权失败：授权服务器未返回 access token")
		}
	}
	version := appVersion()
	platform := runtime.GOOS
	payload := map[string]any{
		"access_token":  token,
		"license_token": token,
		"device_id":     deviceID,
		"app_version":   version,
		"platform":      platform,
	}
	data, err := s.callLicenseV2API(ctx, state, "/license/logout", payload, token, token, deviceID, version, platform)
	if err != nil && !isInactiveLicenseSessionError(err) {
		logger.Errorf("license logout failed err=%v", err)
		return LicenseAPIResult{}, err
	}
	if err := s.clearRemoteLicenseState(); err != nil {
		return LicenseAPIResult{}, err
	}
	if data == nil {
		data = map[string]any{}
	}
	data["status"] = "inactive"
	logger.Infof("license logout completed status=inactive")
	return licenseResult("1", "success", data), nil
}

// UnbindLicenseDevice removes the server-side device binding after the user
// confirms the current activation code. A later activation creates a new token.
func (s *ProxyService) UnbindLicenseDevice(req LicenseActionRequest) (LicenseAPIResult, error) {
	code := strings.TrimSpace(req.Code)
	if code == "" {
		return LicenseAPIResult{}, errors.New("请输入激活码")
	}
	state, err := loadCursorLicenseState()
	if err != nil {
		return LicenseAPIResult{}, err
	}
	token := strings.TrimSpace(state.AccessToken)
	if token == "" {
		token = strings.TrimSpace(state.LicenseToken)
	}
	deviceID := strings.TrimSpace(state.DeviceID)
	if deviceID == "" {
		deviceID, err = cursor.GetDeviceID()
		if err != nil {
			return LicenseAPIResult{}, err
		}
	}
	version := appVersion()
	platform := runtime.GOOS
	payload := map[string]any{
		"license_code": code,
		"device_id":    deviceID,
		"app_version":  version,
		"platform":     platform,
	}
	var data map[string]any
	callUnbind := func() (map[string]any, error) {
		if token != "" {
			payload["access_token"] = token
			payload["license_token"] = token
			return s.callLicenseV2API(context.Background(), state, "/license/unbind-device", payload, token, token, code, deviceID, version, platform)
		}
		return s.callLicenseV2RecoveryAPI(context.Background(), "/license/unbind-device", payload, code, deviceID, version, platform)
	}
	data, err = callUnbind()
	if apiErr, ok := err.(*licenseAPIError); ok && apiErr.Code == "429" && apiErr.RetryAfter > 0 && apiErr.RetryAfter <= 60*time.Second {
		time.Sleep(apiErr.RetryAfter)
		data, err = callUnbind()
	}
	if err != nil {
		logger.Errorf("license device unbind failed code=%s err=%v", maskLicenseCode(code), err)
		return LicenseAPIResult{}, err
	}
	if err := s.clearRemoteLicenseState(); err != nil {
		return LicenseAPIResult{}, err
	}
	if data == nil {
		data = map[string]any{}
	}
	data["status"] = "inactive"
	return licenseResult("1", "success", data), nil
}

// SwitchLicenseDevice 当前新版授权系统暂不支持客户端切换设备。
func (s *ProxyService) SwitchLicenseDevice(LicenseSwitchDeviceRequest) (LicenseAPIResult, error) {
	return LicenseAPIResult{}, errors.New("当前版本暂不支持客户端切换设备")
}

func (s *ProxyService) applyRemoteLicenseData(data map[string]any) error {
	return s.applyRemoteLicenseDataWithMode(data, false)
}

func (s *ProxyService) applyRemoteLicenseReadOnlyData(data map[string]any) error {
	return s.applyRemoteLicenseDataWithMode(data, true)
}

func (s *ProxyService) applyRemoteLicenseDataWithMode(data map[string]any, tolerateModelError bool) error {
	if data == nil {
		return nil
	}
	state, _ := loadCursorLicenseState()
	previousData := cloneLicenseData(state.Data)
	previousCode := strings.TrimSpace(state.LicenseCode)
	previousUsageCacheToken := usageCacheTokenFromState(state)
	if stringFromMap(data, "access_token") != "" || stringFromMap(data, "refresh_token") != "" {
		if err := applyLicenseV2Tokens(&state, data); err != nil {
			return err
		}
	}
	if token := stringFromMap(data, "license_token"); token != "" {
		state.LicenseToken = token
	}
	if code := stringFromMap(data, "license_code"); code != "" {
		state.LicenseCode = code
		if previousCode == "" || !strings.EqualFold(previousCode, code) {
			state.UsageCacheToken = strings.TrimSpace(state.LicenseToken)
		}
	}
	if strings.TrimSpace(state.UsageCacheToken) == "" {
		state.UsageCacheToken = previousUsageCacheToken
	}
	if strings.TrimSpace(state.UsageCacheToken) == "" {
		state.UsageCacheToken = strings.TrimSpace(state.LicenseToken)
	}
	if masked := stringFromMap(data, "license_code_masked"); masked != "" {
		state.LicenseCodeMasked = masked
	}
	if status := stringFromMap(data, "status"); status != "" {
		state.Status = status
	}
	if expiresAt := stringFromMap(data, "expires_at"); expiresAt != "" {
		state.ExpiresAt = expiresAt
	}
	if poll := intFromMap(data, "poll_interval_seconds"); poll > 0 {
		state.PollInterval = poll
	}
	// Load every model from every authorized group. Each adapter keeps the
	// group's own key and endpoint, so Cursor routes by the selected model.
	state.SelectedGroupID = ""
	delete(data, "selected_model_group_id")
	adapters, ok, modelErr := modelAdaptersFromLicenseData(data, "")
	if modelErr != nil && !tolerateModelError {
		return modelErr
	}
	if modelErr != nil {
		logger.Infof("license read-only state retained cached model config err=%v", modelErr)
	}
	if modelErr != nil && previousData != nil {
		if previousGroups, exists := previousData["model_groups"]; exists {
			data["model_groups"] = previousGroups
		} else {
			delete(data, "model_groups")
		}
	} else if modelErr != nil {
		delete(data, "model_groups")
	}
	persistedData := cloneLicenseData(data)
	delete(persistedData, "refresh_token")
	delete(persistedData, "refresh_token_expires_at")
	state.Data = persistedData
	state.SyncedAt = time.Now().Format(time.RFC3339)
	if err := saveCursorLicenseState(state); err != nil {
		return err
	}
	if modelErr != nil {
		return nil
	}
	if ok {
		if err := s.saveSelectedLicenseGroupConfig(adapters); err != nil {
			if tolerateModelError {
				logger.Infof("license read-only state retained previous local model config err=%v", err)
				return nil
			}
			return err
		}
	}
	return nil
}

func (s *ProxyService) saveSelectedLicenseGroupConfig(adapters []serverconfig.ModelAdapterConfig) error {
	if len(adapters) == 0 {
		return errors.New("授权服务器未返回可用模型配置")
	}
	cfg, err := s.LoadUserConfig()
	if err != nil {
		// 激活时即将完整替换本地模型适配器。旧版本或用户手工配置中
		// 若残留了不再允许的 endpoint，不能让它阻断新授权配置写入。
		// 其他配置解析/存储错误仍需原样返回，避免掩盖真正的损坏。
		if !strings.Contains(err.Error(), "模型服务地址不在允许范围内") {
			return err
		}
		logger.Infof("license model config replacement discarded stale endpoint err=%v", err)
		cfg = serverconfig.DefaultConfig()
	}
	cfg.ModelAdapters = adapters
	cfg.Routing.Mode = serverconfig.DefaultRoutingMode
	return s.SaveUserConfig(cfg)
}

func (s *ProxyService) clearRemoteLicenseState() error {
	var finalErr error
	state, err := loadCursorLicenseState()
	if err == nil && (state.DevicePrivateKeyEncrypted != "" || state.DevicePublicKey != "") {
		preserved := cursorLicenseState{
			ProtocolVersion:           state.ProtocolVersion,
			DeviceID:                  state.DeviceID,
			DevicePublicKey:           state.DevicePublicKey,
			DevicePrivateKeyEncrypted: state.DevicePrivateKeyEncrypted,
			ResponseSigningKeyID:      state.ResponseSigningKeyID,
		}
		if saveErr := saveCursorLicenseState(preserved); saveErr != nil {
			finalErr = errors.Join(finalErr, saveErr)
		}
	} else if err == nil {
		if removeErr := os.Remove(licenseStatePath()); removeErr != nil && !os.IsNotExist(removeErr) {
			finalErr = errors.Join(finalErr, removeErr)
		}
	} else if !os.IsNotExist(err) {
		finalErr = errors.Join(finalErr, err)
	}
	return errors.Join(finalErr, s.clearRemoteLicenseModelAdapters())
}

func (s *ProxyService) markRemoteLicenseQuotaExceeded(token string) error {
	state, err := loadCursorLicenseState()
	if err != nil {
		return err
	}
	if strings.TrimSpace(state.LicenseToken) == "" {
		state.LicenseToken = strings.TrimSpace(token)
	}
	state.Status = "quota_exceeded"
	if state.Data == nil {
		state.Data = map[string]any{}
	}
	state.Data["status"] = "quota_exceeded"
	state.SyncedAt = time.Now().Format(time.RFC3339)
	return saveCursorLicenseState(state)
}

func shouldRetainQuotaExceededState(state cursorLicenseState, err error) bool {
	return isLicenseQuotaExceededError(err) ||
		(strings.EqualFold(strings.TrimSpace(state.Status), "quota_exceeded") && isInactiveLicenseSessionError(err))
}

func licenseQuotaExceededResponseData(err error) map[string]any {
	var responseErr *licenseQuotaExceededResponseError
	if !errors.As(err, &responseErr) || responseErr == nil || responseErr.Data == nil {
		return nil
	}
	return cloneLicenseData(responseErr.Data)
}

func (s *ProxyService) quotaExceededLicenseResult(token string, refreshUsage bool, responseData ...map[string]any) (LicenseAPIResult, error) {
	if len(responseData) > 0 && responseData[0] != nil {
		data := cloneLicenseData(responseData[0])
		data["status"] = "quota_exceeded"
		decryptToken := stringFromMap(data, "access_token")
		if decryptToken == "" {
			decryptToken = strings.TrimSpace(token)
		}
		if decryptToken != "" {
			// /license/sync omits license_token from its response, although model
			// keys are encrypted with the current access token. /license/refresh
			// rotates that token, so the response value must take precedence.
			data["license_token"] = decryptToken
		}
		if err := s.applyRemoteLicenseReadOnlyData(data); err != nil {
			return LicenseAPIResult{}, err
		}
	}
	if err := s.markRemoteLicenseQuotaExceeded(token); err != nil {
		return LicenseAPIResult{}, err
	}
	var usageErr error
	if refreshUsage {
		state, loadErr := loadCursorLicenseState()
		if loadErr != nil {
			usageErr = loadErr
		} else {
			usageErr = s.refreshUsageCacheForToken(usageCacheTokenFromState(state))
		}
	} else {
		usageErr = s.EnsureUsageCacheForCurrentLicense()
	}
	if usageErr != nil {
		logger.Infof("quota-exceeded usage cache sync skipped err=%v", usageErr)
	}
	state, err := loadCursorLicenseState()
	if err != nil {
		return LicenseAPIResult{}, err
	}
	data := cloneLicenseData(state.Data)
	data["status"] = "quota_exceeded"
	if strings.TrimSpace(state.LicenseToken) != "" {
		data["license_token"] = state.LicenseToken
	}
	if strings.TrimSpace(state.LicenseCode) != "" {
		data["license_code"] = state.LicenseCode
	}
	if strings.TrimSpace(state.LicenseCodeMasked) != "" {
		data["license_code_masked"] = state.LicenseCodeMasked
	}
	if strings.TrimSpace(state.ExpiresAt) != "" {
		data["expires_at"] = state.ExpiresAt
	}
	if state.PollInterval > 0 {
		data["poll_interval_seconds"] = state.PollInterval
	}
	return licenseResult("1", "额度已用完，无法启动服务", publicLicenseData(data)), nil
}

func (s *ProxyService) clearRemoteLicenseModelAdapters() error {
	cfg, err := s.LoadUserConfig()
	if err != nil {
		return err
	}
	cfg.ModelAdapters = nil
	cfg.Routing.Mode = serverconfig.DefaultRoutingMode
	return s.SaveUserConfig(cfg)
}

func modelAdaptersFromLicenseData(data map[string]any, selectedGroupID string) ([]serverconfig.ModelAdapterConfig, bool, error) {
	rawGroups, ok := data["model_groups"]
	if !ok {
		return nil, false, nil
	}
	encoded, err := json.Marshal(rawGroups)
	if err != nil {
		return nil, true, err
	}
	var groups []remoteModelGroup
	if err := json.Unmarshal(encoded, &groups); err != nil {
		return nil, true, err
	}
	adapters := make([]serverconfig.ModelAdapterConfig, 0)
	selectedGroupID = strings.TrimSpace(selectedGroupID)
	for _, group := range groups {
		if selectedGroupID != "" && strings.TrimSpace(group.GroupID) != selectedGroupID {
			continue
		}
		provider := strings.ToLower(strings.TrimSpace(group.Provider))
		baseURL := strings.TrimSpace(group.BaseURL)
		apiKey := strings.TrimSpace(group.APIKey)
		encryptedAPIKey := strings.TrimSpace(group.APIKeyEncrypted)
		if encryptedAPIKey == "" {
			encryptedAPIKey = strings.TrimSpace(group.EncryptedAPIKey)
		}
		if encryptedAPIKey == "" && strings.HasPrefix(apiKey, "v1:") {
			encryptedAPIKey = apiKey
			apiKey = ""
		}
		if encryptedAPIKey != "" {
			token := strings.TrimSpace(stringFromMap(data, "license_token"))
			if token == "" {
				token = strings.TrimSpace(stringFromMap(data, "token"))
			}
			decrypted, decryptErr := securekeys.DecryptRemote(encryptedAPIKey, token, licenseSignSecret())
			if decryptErr != nil {
				return nil, true, fmt.Errorf("授权模型 key 解密失败（分组 %s）: %w", group.GroupID, decryptErr)
			}
			apiKey = strings.TrimSpace(decrypted)
		}
		for _, model := range group.Models {
			modelID := strings.TrimSpace(model.ModelID)
			if provider == "" || baseURL == "" || apiKey == "" || modelID == "" {
				continue
			}
			displayName := strings.TrimSpace(model.DisplayName)
			if displayName == "" {
				displayName = modelID
			}
			multiplier := normalizeRemoteModelMultiplier(model.Multiplier)
			multiplierLabel := formatRemoteModelMultiplier(multiplier) + "x"
			adapter := serverconfig.ModelAdapterConfig{
				DisplayName:          displayName,
				Type:                 provider,
				BaseURL:              baseURL,
				APIKey:               apiKey,
				TooltipData:          "倍率：" + multiplierLabel,
				ModelID:              modelID,
				Multiplier:           multiplier,
				ReasoningEffort:      "medium",
				OpenAIEndpoint:       modelchannel.NormalizeOpenAIEndpoint(provider, group.OpenAIEndpoint),
				ContextWindowTokens:  model.ContextWindowTokens,
				MaxCompletionTokens:  model.MaxCompletionTokens,
				AnthropicMaxTokens:   model.AnthropicMaxTokens,
				ThinkingBudgetTokens: model.ThinkingBudgetTokens,
			}
			if provider == "anthropic" {
				adapter.AnthropicThinkingEffort = "xhigh"
			}
			adapters = append(adapters, adapter)
		}
	}
	if len(adapters) == 0 {
		return nil, true, errors.New("授权服务器未返回可用模型配置")
	}
	normalized, err := serverconfig.NormalizeModelAdapterConfigs(adapters)
	if err != nil {
		return nil, true, err
	}
	return normalized, true, nil
}

func normalizeRemoteModelMultiplier(value float64) float64 {
	if value <= 0 {
		return 1
	}
	return value
}

func formatRemoteModelMultiplier(value float64) string {
	formatted := strconv.FormatFloat(normalizeRemoteModelMultiplier(value), 'f', 4, 64)
	formatted = strings.TrimRight(strings.TrimRight(formatted, "0"), ".")
	if !strings.Contains(formatted, ".") {
		formatted += ".0"
	}
	return formatted
}

func firstRemoteModelGroupID(data map[string]any) string {
	rawGroups, ok := data["model_groups"]
	if !ok {
		return ""
	}
	encoded, err := json.Marshal(rawGroups)
	if err != nil {
		return ""
	}
	var groups []remoteModelGroup
	if err := json.Unmarshal(encoded, &groups); err != nil {
		return ""
	}
	for _, group := range groups {
		if groupID := strings.TrimSpace(group.GroupID); groupID != "" {
			return groupID
		}
	}
	return ""
}

func remoteModelGroupCount(data map[string]any) int {
	if data == nil {
		return 0
	}
	rawGroups, ok := data["model_groups"]
	if !ok {
		return 0
	}
	encoded, err := json.Marshal(rawGroups)
	if err != nil {
		return 0
	}
	var groups []json.RawMessage
	if json.Unmarshal(encoded, &groups) != nil {
		return 0
	}
	return len(groups)
}

func remoteModelCount(data map[string]any) int {
	if data == nil {
		return 0
	}
	rawGroups, ok := data["model_groups"]
	if !ok {
		return 0
	}
	encoded, err := json.Marshal(rawGroups)
	if err != nil {
		return 0
	}
	var groups []remoteModelGroup
	if json.Unmarshal(encoded, &groups) != nil {
		return 0
	}
	total := 0
	for _, group := range groups {
		total += len(group.Models)
	}
	return total
}

func maskLicenseCode(code string) string {
	trimmed := strings.TrimSpace(code)
	if len(trimmed) <= 6 {
		return "***"
	}
	return trimmed[:3] + "****" + trimmed[len(trimmed)-3:]
}

func maskActivationCode(code string) string {
	trimmed := strings.TrimSpace(code)
	if len(trimmed) <= 8 {
		return "***"
	}
	return trimmed[:4] + "****" + trimmed[len(trimmed)-4:]
}

func publicLicenseData(data map[string]any) map[string]any {
	if data == nil {
		return map[string]any{}
	}
	output := make(map[string]any, len(data))
	for key, value := range data {
		switch key {
		case "access_token", "access_token_expires_at", "refresh_token", "refresh_token_expires_at", "device_signature", "device_public_key":
			continue
		case "license_token":
			output[key] = licenseManagedTokenMarker
			continue
		}
		if key == "model_groups" {
			output[key] = publicModelGroups(value)
			continue
		}
		output[key] = value
	}
	return output
}

func cloneLicenseData(data map[string]any) map[string]any {
	output := make(map[string]any, len(data))
	for key, value := range data {
		output[key] = value
	}
	return output
}

func publicModelGroups(rawGroups any) []map[string]any {
	encoded, err := json.Marshal(rawGroups)
	if err != nil {
		return []map[string]any{}
	}
	var groups []remoteModelGroup
	if err := json.Unmarshal(encoded, &groups); err != nil {
		return []map[string]any{}
	}
	output := make([]map[string]any, 0, len(groups))
	for _, group := range groups {
		groupID := strings.TrimSpace(group.GroupID)
		provider := strings.TrimSpace(group.Provider)
		groupName := strings.TrimSpace(group.GroupName)
		if groupName == "" {
			groupName = groupID
		}
		label := groupName
		if provider != "" && !strings.Contains(strings.ToLower(label), strings.ToLower(provider)) {
			label = strings.TrimSpace(label + " / " + provider)
		}
		output = append(output, map[string]any{
			"group_id":    groupID,
			"group_name":  groupName,
			"provider":    provider,
			"label":       label,
			"model_count": len(group.Models),
		})
	}
	return output
}

func licenseSignSecret() string {
	if value := strings.TrimSpace(os.Getenv(licenseSignSecretEnvName)); value != "" {
		return value
	}
	return licenseSignSecretDefault
}

func appVersion() string {
	if version := strings.TrimSpace(buildinfo.Version); version != "" {
		return version
	}
	return "1.0.45.3-beta"
}

func licenseStatePath() string {
	return filepath.Join(appdata.DataRootPath(), licenseStateFileName)
}

func loadCursorLicenseState() (cursorLicenseState, error) {
	var state cursorLicenseState
	data, err := os.ReadFile(licenseStatePath())
	if err != nil {
		if os.IsNotExist(err) {
			return state, nil
		}
		return state, err
	}
	if err := json.Unmarshal(data, &state); err != nil {
		return cursorLicenseState{}, err
	}
	return state, nil
}

func saveCursorLicenseState(state cursorLicenseState) error {
	if err := os.MkdirAll(filepath.Dir(licenseStatePath()), 0o755); err != nil {
		return err
	}
	data, err := json.MarshalIndent(state, "", "  ")
	if err != nil {
		return err
	}
	return os.WriteFile(licenseStatePath(), data, 0o600)
}

func licenseResponseCode(value any) string {
	switch item := value.(type) {
	case float64:
		return strconv.FormatInt(int64(item), 10)
	case float32:
		return strconv.FormatInt(int64(item), 10)
	case int:
		return strconv.Itoa(item)
	case int64:
		return strconv.FormatInt(item, 10)
	case json.Number:
		return strings.TrimSpace(item.String())
	case string:
		return strings.TrimSpace(item)
	default:
		return strings.TrimSpace(fmt.Sprint(value))
	}
}

func stringFromMap(data map[string]any, key string) string {
	if data == nil {
		return ""
	}
	switch value := data[key].(type) {
	case nil:
		return ""
	case string:
		text := strings.TrimSpace(value)
		if isNilLikeString(text) {
			return ""
		}
		return text
	case fmt.Stringer:
		text := strings.TrimSpace(value.String())
		if isNilLikeString(text) {
			return ""
		}
		return text
	default:
		text := strings.TrimSpace(fmt.Sprint(value))
		if isNilLikeString(text) {
			return ""
		}
		return text
	}
}

func isNilLikeString(value string) bool {
	text := strings.TrimSpace(strings.ToLower(value))
	return text == "<nil>" || text == "null" || text == "undefined"
}

func intFromMap(data map[string]any, key string) int {
	if data == nil {
		return 0
	}
	switch value := data[key].(type) {
	case int:
		return value
	case float64:
		return int(value)
	case string:
		parsed, _ := strconv.Atoi(strings.TrimSpace(value))
		return parsed
	default:
		return 0
	}
}

func licenseResult(code string, message string, data map[string]any) LicenseAPIResult {
	if data == nil {
		data = map[string]any{}
	}
	return LicenseAPIResult{
		Code:    code,
		Message: message,
		Data:    data,
	}
}

// QueryUsageRecords 查询当前激活授权对应的本地请求明细。
// 明细由本机按 license_token 分桶后的 usage 文件提供，不再访问授权服务器。
func (s *ProxyService) QueryUsageRecords(req UsageRecordsRequest) (UsageRecordsResult, error) {
	token := strings.TrimSpace(req.LicenseToken)
	if token == "" {
		state, _ := loadCursorLicenseState()
		token = usageCacheTokenFromState(state)
	}
	if isNilLikeString(token) || token == "" {
		return UsageRecordsResult{}, errors.New("请先激活授权")
	}
	query := historymetrics.UsageRecordsQuery{
		Page:           req.Page,
		PageSize:       req.PageSize,
		StartTime:      strings.TrimSpace(req.StartTime),
		EndTime:        strings.TrimSpace(req.EndTime),
		RequestID:      strings.TrimSpace(req.RequestID),
		ConversationID: strings.TrimSpace(req.ConversationID),
		RuntimeModelID: strings.TrimSpace(req.RuntimeModelID),
	}
	data, err := historymetrics.LoadUsageRecords(appdata.UsageFilePathForLicenseToken(token), query)
	if err != nil {
		return UsageRecordsResult{}, fmt.Errorf("解析本地使用明细失败: %w", err)
	}
	return UsageRecordsResult{Code: "1", Message: "success", Data: data}, nil
}

// EnsureUsageCacheForCurrentLicense 确保当前授权对应的本地 usage 缓存存在。
// 该方法会优先使用分卡密路径，其次尝试从授权服务器同步，最后回落到旧版全局 usage.json。
func (s *ProxyService) EnsureUsageCacheForCurrentLicense() error {
	state, err := loadCursorLicenseState()
	if err != nil {
		return err
	}
	token := usageCacheTokenFromState(state)
	if isNilLikeString(token) || token == "" {
		return nil
	}
	return s.ensureUsageCacheForToken(token)
}

func (s *ProxyService) ensureUsageCacheFromRemoteState(data map[string]any) error {
	state, err := loadCursorLicenseState()
	if err != nil {
		return err
	}
	return s.ensureUsageCacheForToken(usageCacheTokenFromState(state))
}

func (s *ProxyService) refreshUsageCacheFromRemoteState(data map[string]any) error {
	state, err := loadCursorLicenseState()
	if err != nil {
		return err
	}
	return s.refreshUsageCacheForToken(usageCacheTokenFromState(state))
}

func usageCacheTokenFromState(state cursorLicenseState) string {
	if token := strings.TrimSpace(state.UsageCacheToken); token != "" {
		return token
	}
	if token := strings.TrimSpace(state.LicenseToken); token != "" {
		return token
	}
	return strings.TrimSpace(state.AccessToken)
}

func (s *ProxyService) refreshUsageCacheForToken(token string) error {
	if s == nil {
		return nil
	}
	s.usageCacheMu.Lock()
	defer s.usageCacheMu.Unlock()
	trimmed := strings.TrimSpace(token)
	if trimmed == "" {
		return nil
	}
	path := appdata.UsageFilePathForLicenseToken(trimmed)
	if err := s.syncUsageCacheForToken(trimmed, path, true); err != nil {
		return err
	}
	s.usageCacheReadyToken = trimmed
	s.usageCacheReadyPath = path
	return nil
}

func (s *ProxyService) ensureUsageCacheForToken(token string) error {
	if s == nil {
		return nil
	}
	s.usageCacheMu.Lock()
	defer s.usageCacheMu.Unlock()

	trimmed := strings.TrimSpace(token)
	if trimmed == "" {
		return nil
	}
	path := appdata.UsageFilePathForLicenseToken(trimmed)
	if path == "" {
		return nil
	}
	if s.usageCacheReadyToken == trimmed && s.usageCacheReadyPath == path {
		return nil
	}
	logger.Infof("usage cache probe token=%s path=%s", maskLicenseCode(trimmed), path)
	if syncState, ok, syncErr := historymetrics.LoadUsageSyncState(path); syncErr == nil && ok {
		summary, _ := historymetrics.LoadUsageSummary(path)
		logger.Infof("usage cache already present token=%s snapshot_id=%s last_seq=%d provider_calls=%d turns=%d tokens=%d", maskLicenseCode(trimmed), syncState.SnapshotID, syncState.LastSeq, summary.ProviderCallsTotal, summary.TurnsTotal, summary.RequestTokensTotal)
		s.usageCacheReadyToken = trimmed
		s.usageCacheReadyPath = path
		return nil
	} else if syncErr != nil {
		return syncErr
	}
	if err := s.syncUsageCacheForToken(trimmed, path, false); err != nil {
		if migrated, migrateErr := migrateLegacyUsageCache(path); migrateErr == nil && migrated {
			logger.Infof("usage cache migrated from legacy file token=%s path=%s", maskLicenseCode(trimmed), path)
			return nil
		}
		return err
	}
	seededSummary, verifyErr := historymetrics.LoadUsageSummary(path)
	if verifyErr != nil {
		return fmt.Errorf("校验 usage 缓存失败: %w", verifyErr)
	}
	logger.Infof("usage cache seeded token=%s path=%s provider_calls=%d turns=%d tokens=%d", maskLicenseCode(trimmed), path, seededSummary.ProviderCallsTotal, seededSummary.TurnsTotal, seededSummary.RequestTokensTotal)
	s.usageCacheReadyToken = trimmed
	s.usageCacheReadyPath = path
	return nil
}

func (s *ProxyService) syncUsageCacheForToken(token string, path string, preferIncremental bool) error {
	state, hasCursor, err := historymetrics.LoadUsageSyncState(path)
	if err != nil {
		return err
	}
	if preferIncremental && hasCursor {
		resetRequired, err := s.syncRemoteUsageIncremental(token, path, state)
		if err != nil {
			if isInactiveLicenseSessionError(err) {
				_ = s.clearRemoteLicenseState()
			}
			return err
		}
		if !resetRequired {
			return nil
		}
		logger.Infof("usage incremental cursor reset requested token=%s snapshot_id=%s last_seq=%d", maskLicenseCode(token), state.SnapshotID, state.LastSeq)
	}
	records, snapshotState, err := s.fetchRemoteUsageSnapshot(token)
	if err != nil {
		if isInactiveLicenseSessionError(err) {
			_ = s.clearRemoteLicenseState()
		}
		return err
	}
	if err := historymetrics.SeedUsageSnapshot(path, records, snapshotState); err != nil {
		return err
	}
	logger.Infof("usage snapshot stored token=%s path=%s records=%d snapshot_id=%s last_seq=%d", maskLicenseCode(token), path, len(records), snapshotState.SnapshotID, snapshotState.LastSeq)
	return nil
}

func migrateLegacyUsageCache(dstPath string) (bool, error) {
	legacyPath := appdata.LegacyUsageFilePath()
	if strings.TrimSpace(dstPath) == "" || strings.TrimSpace(legacyPath) == "" {
		return false, nil
	}
	if _, err := os.Stat(dstPath); err == nil {
		return false, nil
	} else if !os.IsNotExist(err) {
		return false, err
	}
	body, err := os.ReadFile(legacyPath)
	if err != nil {
		if os.IsNotExist(err) {
			return false, nil
		}
		return false, err
	}
	if len(bytes.TrimSpace(body)) == 0 {
		return false, nil
	}
	if err := os.MkdirAll(filepath.Dir(dstPath), 0o700); err != nil {
		return false, err
	}
	tempFile, err := os.CreateTemp(filepath.Dir(dstPath), filepath.Base(dstPath)+".legacy-*")
	if err != nil {
		return false, err
	}
	tempPath := tempFile.Name()
	defer func() {
		_ = tempFile.Close()
		_ = os.Remove(tempPath)
	}()
	if _, err := tempFile.Write(body); err != nil {
		return false, err
	}
	if err := tempFile.Close(); err != nil {
		return false, err
	}
	if err := os.Rename(tempPath, dstPath); err != nil {
		return false, err
	}
	return true, nil
}

func (s *ProxyService) fetchRemoteUsageSnapshot(token string) ([]historymetrics.UsageRecord, historymetrics.UsageSyncState, error) {
	state, err := loadCursorLicenseState()
	if err != nil {
		return nil, historymetrics.UsageSyncState{}, err
	}
	token = strings.TrimSpace(state.AccessToken)
	if token == "" {
		token = strings.TrimSpace(state.LicenseToken)
	}
	deviceID := strings.TrimSpace(state.DeviceID)
	if deviceID == "" {
		deviceID, err = cursor.GetDeviceID()
	}
	if err != nil {
		return nil, historymetrics.UsageSyncState{}, err
	}
	version := appVersion()
	platform := runtime.GOOS
	page := 1
	snapshotID := ""
	collected := make([]historymetrics.UsageRecord, 0)
	serverMaxSeq := int64(0)
	for {
		payload := map[string]any{
			"access_token":  token,
			"license_token": token,
			"device_id":     deviceID,
			"sync_mode":     "snapshot",
			"after_seq":     0,
			"snapshot_id":   snapshotID,
			"page":          page,
			"page_size":     usageSyncPageSize,
			"app_version":   version,
			"platform":      platform,
		}
		raw, err := s.callLicenseV2API(
			context.Background(), state, "/license/usage-records", payload, token,
			token, deviceID, "snapshot", "0", snapshotID, strconv.Itoa(page), strconv.Itoa(usageSyncPageSize), version, platform, "", "", "", "", "",
		)
		if err != nil {
			return nil, historymetrics.UsageSyncState{}, err
		}
		pageData, err := decodeRemoteUsageRecordsPage(raw)
		if err != nil {
			return nil, historymetrics.UsageSyncState{}, err
		}
		if !strings.EqualFold(strings.TrimSpace(pageData.Sync.Mode), "snapshot") {
			return nil, historymetrics.UsageSyncState{}, errors.New("授权服务器未返回 snapshot 模式响应")
		}
		responseSnapshotID := strings.TrimSpace(pageData.Sync.SnapshotID)
		if responseSnapshotID == "" {
			return nil, historymetrics.UsageSyncState{}, errors.New("授权服务器快照响应缺少 snapshot_id")
		}
		if snapshotID == "" {
			snapshotID = responseSnapshotID
		} else if snapshotID != responseSnapshotID {
			return nil, historymetrics.UsageSyncState{}, errors.New("授权服务器快照在分页期间发生变化")
		}
		for _, item := range pageData.Items {
			collected = append(collected, historyUsageRecordFromRemote(item))
			if item.ChangeSeq > serverMaxSeq {
				serverMaxSeq = item.ChangeSeq
			}
		}
		serverMaxSeq = maxInt64(serverMaxSeq, pageData.Sync.ServerMaxSeq, pageData.Sync.ToSeq)
		if pageData.Total <= 0 || len(collected) >= pageData.Total || len(pageData.Items) == 0 {
			break
		}
		page++
		if page > usageSyncMaxBatches {
			return nil, historymetrics.UsageSyncState{}, errors.New("授权服务器快照分页超过安全上限")
		}
	}
	return collected, historymetrics.UsageSyncState{
		SnapshotID:   snapshotID,
		LastSeq:      serverMaxSeq,
		ServerMaxSeq: serverMaxSeq,
		SyncedAt:     time.Now().UTC(),
	}, nil
}

func (s *ProxyService) syncRemoteUsageIncremental(token string, path string, state historymetrics.UsageSyncState) (bool, error) {
	licenseState, err := loadCursorLicenseState()
	if err != nil {
		return false, err
	}
	token = strings.TrimSpace(licenseState.AccessToken)
	if token == "" {
		token = strings.TrimSpace(licenseState.LicenseToken)
	}
	deviceID := strings.TrimSpace(licenseState.DeviceID)
	if deviceID == "" {
		deviceID, err = cursor.GetDeviceID()
	}
	if err != nil {
		return false, err
	}
	version := appVersion()
	platform := runtime.GOOS
	for batch := 1; batch <= usageSyncMaxBatches; batch++ {
		afterSeq := state.LastSeq
		payload := map[string]any{
			"access_token":  token,
			"license_token": token,
			"device_id":     deviceID,
			"sync_mode":     "incremental",
			"after_seq":     afterSeq,
			"snapshot_id":   state.SnapshotID,
			"page_size":     usageSyncPageSize,
			"app_version":   version,
			"platform":      platform,
		}
		raw, err := s.callLicenseV2API(
			context.Background(), licenseState, "/license/usage-records", payload, token,
			token, deviceID, "incremental", strconv.FormatInt(afterSeq, 10), state.SnapshotID, strconv.Itoa(usageSyncPageSize), version, platform,
		)
		if err != nil {
			return false, err
		}
		pageData, err := decodeRemoteUsageRecordsPage(raw)
		if err != nil {
			return false, err
		}
		if !strings.EqualFold(strings.TrimSpace(pageData.Sync.Mode), "incremental") {
			return false, errors.New("授权服务器未返回 incremental 模式响应")
		}
		if pageData.Sync.ResetRequired {
			logger.Infof("usage incremental reset required token=%s reason=%s", maskLicenseCode(token), strings.TrimSpace(pageData.Sync.ResetReason))
			return true, nil
		}
		responseSnapshotID := strings.TrimSpace(pageData.Sync.SnapshotID)
		if responseSnapshotID == "" || responseSnapshotID != strings.TrimSpace(state.SnapshotID) {
			return false, errors.New("授权服务器增量响应 snapshot_id 不匹配")
		}
		if pageData.Sync.FromSeq != afterSeq {
			return false, errors.New("授权服务器增量响应 from_seq 与请求水位不一致")
		}
		records := make([]historymetrics.UsageRecord, 0, len(pageData.Items))
		toSeq := pageData.Sync.ToSeq
		for _, item := range pageData.Items {
			records = append(records, historyUsageRecordFromRemote(item))
			if item.ChangeSeq > toSeq {
				toSeq = item.ChangeSeq
			}
		}
		if toSeq < afterSeq {
			return false, errors.New("授权服务器增量水位发生回退")
		}
		if pageData.Sync.HasMore && toSeq <= afterSeq {
			return false, errors.New("授权服务器增量响应未推进水位")
		}
		nextState := historymetrics.UsageSyncState{
			SnapshotID:   responseSnapshotID,
			LastSeq:      toSeq,
			ServerMaxSeq: maxInt64(toSeq, pageData.Sync.ServerMaxSeq),
			SyncedAt:     time.Now().UTC(),
		}
		mergeResult, err := historymetrics.MergeUsageDelta(path, records, nextState)
		if err != nil {
			return false, err
		}
		logger.Infof("usage incremental merged token=%s batch=%d from_seq=%d to_seq=%d server_max_seq=%d fetched=%d merged=%d deduplicated=%d deleted=%d has_more=%t", maskLicenseCode(token), batch, afterSeq, toSeq, nextState.ServerMaxSeq, len(records), mergeResult.Merged, mergeResult.Deduplicated, mergeResult.Deleted, pageData.Sync.HasMore)
		state = nextState
		if !pageData.Sync.HasMore {
			return false, nil
		}
	}
	return false, errors.New("授权服务器增量批次超过安全上限")
}

func historyUsageRecordFromRemote(item remoteUsageRecord) historymetrics.UsageRecord {
	return historymetrics.UsageRecord{
		EventID:          item.EventID,
		ChangeSeq:        item.ChangeSeq,
		RecordVersion:    item.RecordVersion,
		Op:               item.Op,
		CreatedAt:        item.CreatedAt,
		UpdatedAt:        item.UpdatedAt,
		Kind:             item.Kind,
		Status:           item.Status,
		Provider:         item.Provider,
		RuntimeModelID:   item.RuntimeModelID,
		RequestID:        item.RequestID,
		ModelCallID:      item.ModelCallID,
		ConversationID:   item.ConversationID,
		InputTokens:      item.InputTokens,
		OutputTokens:     item.OutputTokens,
		CacheReadTokens:  item.CacheReadTokens,
		CacheWriteTokens: item.CacheWriteTokens,
		TotalTokens:      canonicalUsageTotalTokens(item.InputTokens, item.OutputTokens, item.CacheReadTokens, item.CacheWriteTokens),
		TotalCost:        item.TotalCost,
		UsagePresent:     item.UsagePresent,
	}
}

func canonicalUsageTotalTokens(inputTokens, outputTokens, cacheReadTokens, cacheWriteTokens int64) int64 {
	return maxInt64(0, inputTokens) + maxInt64(0, outputTokens) + maxInt64(0, cacheReadTokens) + maxInt64(0, cacheWriteTokens)
}

func maxInt64(values ...int64) int64 {
	var result int64
	for _, value := range values {
		if value > result {
			result = value
		}
	}
	return result
}

func decodeRemoteUsageRecordsPage(raw any) (remoteUsageRecordsPage, error) {
	encoded, err := json.Marshal(raw)
	if err != nil {
		return remoteUsageRecordsPage{}, err
	}
	var page remoteUsageRecordsPage
	if err := json.Unmarshal(encoded, &page); err != nil {
		return remoteUsageRecordsPage{}, err
	}
	if page.Page <= 0 {
		page.Page = 1
	}
	if page.PageSize <= 0 {
		page.PageSize = 100
	}
	return page, nil
}

func decodeRemoteUsageRecords(raw any, defaultPage, defaultPageSize int) (UsageRecordsData, error) {
	encoded, err := json.Marshal(raw)
	if err != nil {
		return UsageRecordsData{}, err
	}
	var object struct {
		Items         []UsageRecord       `json:"items"`
		Total         int                 `json:"total"`
		Page          int                 `json:"page"`
		PageSize      int                 `json:"pageSize"`
		PageSizeSnake int                 `json:"page_size"`
		Summary       UsageRecordsSummary `json:"summary"`
	}
	if len(encoded) > 0 && encoded[0] == '[' {
		if err := json.Unmarshal(encoded, &object.Items); err != nil {
			return UsageRecordsData{}, err
		}
		object.Total = len(object.Items)
	} else if err := json.Unmarshal(encoded, &object); err != nil {
		return UsageRecordsData{}, err
	}
	if object.Page <= 0 {
		object.Page = defaultPage
	}
	if object.PageSize <= 0 {
		object.PageSize = object.PageSizeSnake
	}
	if object.PageSize <= 0 {
		object.PageSize = defaultPageSize
	}
	if object.Total < len(object.Items) {
		object.Total = len(object.Items)
	}
	return UsageRecordsData{
		Items: object.Items, Total: object.Total, Page: object.Page, PageSize: object.PageSize, Summary: object.Summary,
	}, nil
}

// MarshalJSON 用于处理与 MarshalJSON 相关的逻辑。
func (result LicenseAPIResult) MarshalJSON() ([]byte, error) {
	type alias LicenseAPIResult
	output := alias(result)
	if output.Data == nil {
		output.Data = map[string]any{}
	}
	return json.Marshal(output)
}
