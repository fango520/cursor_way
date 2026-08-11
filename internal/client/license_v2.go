package client

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"runtime"
	"strconv"
	"strings"
	"time"

	"cursor/internal/neterrors"
	"cursor/internal/netproxy"
	"cursor/internal/securekeys"
)

const (
	licenseProtocolVersion       = 2
	licenseResponseSigningKeyID  = "f2c3b9078fda255b"
	licenseResponsePublicKeyText = "jUdAraP5gT2U94fD7yIG5opWwkkeJLWhglOOgp2UhTQ"
	licenseManagedTokenMarker    = "v2-managed"
	licenseResponseBodyLimit     = 2 * 1024 * 1024
)

type licenseAPIError struct {
	Code       string
	Message    string
	RetryAfter time.Duration
}

type licenseQuotaExceededResponseError struct {
	Data map[string]any
}

func (err *licenseQuotaExceededResponseError) Error() string {
	return errLicenseQuotaExceeded.Error()
}

func (err *licenseQuotaExceededResponseError) Unwrap() error {
	return errLicenseQuotaExceeded
}

func (err *licenseAPIError) Error() string {
	if err == nil {
		return ""
	}
	if err.Code == "429" && err.RetryAfter > 0 {
		seconds := int64((err.RetryAfter + time.Second - 1) / time.Second)
		return fmt.Sprintf("%s，请在 %d 秒后重试", err.Message, seconds)
	}
	return err.Message
}

func licenseErrorCode(err error) string {
	var apiErr *licenseAPIError
	if errors.As(err, &apiErr) {
		return apiErr.Code
	}
	return ""
}

func ensureLicenseDeviceIdentity(state *cursorLicenseState, deviceID string) (ed25519.PrivateKey, error) {
	if state == nil {
		return nil, errors.New("授权状态未初始化")
	}
	state.ProtocolVersion = licenseProtocolVersion
	state.DeviceID = strings.TrimSpace(deviceID)
	if state.DevicePublicKey != "" && state.DevicePrivateKeyEncrypted != "" {
		privateText, err := securekeys.DecryptLocal(state.DevicePrivateKeyEncrypted)
		if err != nil {
			return nil, fmt.Errorf("读取设备授权私钥失败: %w", err)
		}
		privateBytes, err := base64.RawURLEncoding.DecodeString(strings.TrimSpace(privateText))
		if err != nil || len(privateBytes) != ed25519.PrivateKeySize {
			return nil, errors.New("设备授权私钥格式无效")
		}
		return ed25519.PrivateKey(privateBytes), nil
	}
	publicKey, privateKey, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		return nil, fmt.Errorf("生成设备授权密钥失败: %w", err)
	}
	privateText := base64.RawURLEncoding.EncodeToString(privateKey)
	encryptedPrivateKey, err := securekeys.EncryptLocal(privateText)
	if err != nil {
		return nil, fmt.Errorf("保存设备授权私钥失败: %w", err)
	}
	state.DevicePublicKey = base64.RawURLEncoding.EncodeToString(publicKey)
	state.DevicePrivateKeyEncrypted = encryptedPrivateKey
	state.ResponseSigningKeyID = licenseResponseSigningKeyID
	return privateKey, nil
}

func loadLicensePrivateKey(state cursorLicenseState) (ed25519.PrivateKey, error) {
	if strings.TrimSpace(state.DevicePrivateKeyEncrypted) == "" {
		return nil, errors.New("本地缺少设备授权私钥，请重新激活")
	}
	privateText, err := securekeys.DecryptLocal(state.DevicePrivateKeyEncrypted)
	if err != nil {
		return nil, fmt.Errorf("读取设备授权私钥失败: %w", err)
	}
	privateBytes, err := base64.RawURLEncoding.DecodeString(strings.TrimSpace(privateText))
	if err != nil || len(privateBytes) != ed25519.PrivateKeySize {
		return nil, errors.New("设备授权私钥格式无效，请重新激活")
	}
	return ed25519.PrivateKey(privateBytes), nil
}

func randomLicenseText(size int) (string, error) {
	buffer := make([]byte, size)
	if _, err := rand.Read(buffer); err != nil {
		return "", err
	}
	return base64.RawURLEncoding.EncodeToString(buffer), nil
}

func newLicenseRequestID() (string, error) {
	buffer := make([]byte, 16)
	if _, err := rand.Read(buffer); err != nil {
		return "", err
	}
	buffer[6] = (buffer[6] & 0x0f) | 0x40
	buffer[8] = (buffer[8] & 0x3f) | 0x80
	return fmt.Sprintf("%x-%x-%x-%x-%x", buffer[0:4], buffer[4:6], buffer[6:8], buffer[8:10], buffer[10:16]), nil
}

func licenseV2RequestMessage(endpoint string, timestamp int64, nonce, requestID string, parts ...string) []byte {
	lines := []string{
		"CURSOR-LICENSE-REQUEST-V2",
		"POST",
		endpoint,
		strconv.FormatInt(timestamp, 10),
		nonce,
		requestID,
	}
	for _, part := range parts {
		lines = append(lines, base64.RawURLEncoding.EncodeToString([]byte(part)))
	}
	return []byte(strings.Join(lines, "\n"))
}

func (s *ProxyService) callLicenseV2API(ctx context.Context, state cursorLicenseState, endpoint string, payload map[string]any, bearerToken string, parts ...string) (map[string]any, error) {
	return s.callLicenseV2APIWithSignature(ctx, state, endpoint, payload, bearerToken, true, parts...)
}

func (s *ProxyService) callLicenseV2RecoveryAPI(ctx context.Context, endpoint string, payload map[string]any, parts ...string) (map[string]any, error) {
	return s.callLicenseV2APIWithSignature(ctx, cursorLicenseState{}, endpoint, payload, "", false, parts...)
}

func (s *ProxyService) callLicenseV2APIWithSignature(ctx context.Context, state cursorLicenseState, endpoint string, payload map[string]any, bearerToken string, signDevice bool, parts ...string) (map[string]any, error) {
	nonce, err := randomLicenseText(24)
	if err != nil {
		return nil, fmt.Errorf("生成授权请求 nonce 失败: %w", err)
	}
	requestID, err := newLicenseRequestID()
	if err != nil {
		return nil, fmt.Errorf("生成授权请求 ID 失败: %w", err)
	}
	timestamp := time.Now().Unix()
	if payload == nil {
		payload = map[string]any{}
	}
	payload["protocol_version"] = licenseProtocolVersion
	payload["timestamp"] = timestamp
	payload["nonce"] = nonce
	payload["request_id"] = requestID
	if signDevice {
		privateKey, keyErr := loadLicensePrivateKey(state)
		if keyErr != nil {
			return nil, keyErr
		}
		payload["device_signature"] = base64.RawURLEncoding.EncodeToString(ed25519.Sign(privateKey, licenseV2RequestMessage(endpoint, timestamp, nonce, requestID, parts...)))
	} else {
		delete(payload, "device_signature")
	}
	body, err := json.Marshal(payload)
	if err != nil {
		return nil, err
	}
	request, err := http.NewRequestWithContext(ctx, http.MethodPost, licenseAPIBaseURL+endpoint, bytes.NewReader(body))
	if err != nil {
		return nil, err
	}
	request.Header.Set("Content-Type", "application/json")
	request.Header.Set("User-Agent", "cursor-way/"+appVersion())
	request.Header.Set("X-Cursor-Protocol-Version", "2")
	if token := strings.TrimSpace(bearerToken); token != "" {
		request.Header.Set("Authorization", "Bearer "+token)
	}
	client := s.publicClient
	if client == nil {
		client = netproxy.NewHTTPClient(0)
	}
	response, err := client.Do(request)
	if err != nil {
		if message := neterrors.ServiceTransportMessage(neterrors.LicenseService, err); message != "" {
			return nil, errors.New(message)
		}
		return nil, errors.New("授权服务请求失败：未收到有效响应，请检查网络后重试。")
	}
	defer response.Body.Close()
	rawBody, err := io.ReadAll(io.LimitReader(response.Body, licenseResponseBodyLimit+1))
	if err != nil {
		if message := neterrors.ServiceTransportMessage(neterrors.LicenseService, err); message != "" {
			return nil, errors.New(message)
		}
		return nil, errors.New("授权服务响应读取失败：连接可能已中断，请重试。")
	}
	if len(rawBody) > licenseResponseBodyLimit {
		return nil, errors.New("授权服务响应异常：返回内容超过安全上限。")
	}
	if (response.StatusCode < 200 || response.StatusCode >= 300) && !hasLicenseV2ResponseSignature(response.Header) {
		return nil, &licenseAPIError{
			Code:       strconv.Itoa(response.StatusCode),
			Message:    neterrors.HTTPMessage(neterrors.LicenseService, response.StatusCode),
			RetryAfter: parseRetryAfter(response.Header.Get("Retry-After")),
		}
	}
	if err := verifyLicenseV2Response(response.Header, rawBody, requestID); err != nil {
		if response.StatusCode >= 500 {
			return nil, errors.New(neterrors.HTTPMessage(neterrors.LicenseService, response.StatusCode))
		}
		return nil, errors.New("授权服务响应安全校验失败：" + licenseVerificationUserReason(err) + "。请检查代理、证书和系统时间。")
	}
	var decoded licenseServerResponse
	if err := json.Unmarshal(rawBody, &decoded); err != nil {
		return nil, errors.New("授权服务响应格式异常：未收到有效数据，请稍后重试。")
	}
	responseCode := licenseResponseCode(decoded.Code)
	data, _ := decoded.Data.(map[string]any)
	if response.StatusCode < 200 || response.StatusCode >= 300 || responseCode != "1" {
		message := strings.TrimSpace(decoded.Msg)
		if message == "" {
			message = neterrors.HTTPMessage(neterrors.LicenseService, response.StatusCode)
		}
		message = neterrors.SanitizeText(message)
		switch responseCode {
		case licenseCodeInvalidToken:
			return nil, errInvalidLicenseToken
		case licenseCodeNotLoggedIn:
			return nil, errLicenseNotLoggedIn
		case licenseCodeQuotaExceeded:
			return data, &licenseQuotaExceededResponseError{Data: data}
		}
		if response.StatusCode == http.StatusTooManyRequests {
			responseCode = "429"
		}
		return nil, &licenseAPIError{Code: responseCode, Message: message, RetryAfter: parseRetryAfter(response.Header.Get("Retry-After"))}
	}
	if data == nil {
		return map[string]any{}, nil
	}
	return data, nil
}

func hasLicenseV2ResponseSignature(headers http.Header) bool {
	return strings.TrimSpace(headers.Get("X-Cursor-Signature-Version")) != "" &&
		strings.TrimSpace(headers.Get("X-Cursor-Response-Signature")) != ""
}

func licenseVerificationUserReason(err error) string {
	message := ""
	if err != nil {
		message = err.Error()
	}
	switch {
	case strings.Contains(message, "时间戳"):
		return "响应时间异常或本机时间偏差过大"
	case strings.Contains(message, "request_id"):
		return "响应与当前请求不匹配"
	case strings.Contains(message, "公钥"), strings.Contains(message, "Ed25519"):
		return "响应签名与客户端安全配置不匹配"
	case strings.Contains(message, "签名"):
		return "响应签名缺失或格式异常"
	default:
		return "响应未通过完整性校验"
	}
}

func verifyLicenseV2Response(headers http.Header, rawBody []byte, requestID string) error {
	if strings.TrimSpace(headers.Get("X-Cursor-Signature-Version")) != "2" {
		return errors.New("响应签名版本不是 v2")
	}
	if strings.TrimSpace(headers.Get("X-Cursor-Signing-Key-Id")) != licenseResponseSigningKeyID {
		return errors.New("响应签名公钥 ID 不匹配")
	}
	responseID := strings.TrimSpace(headers.Get("X-Cursor-Request-Id"))
	if responseID != requestID {
		return errors.New("响应 request_id 不匹配")
	}
	timestampText := strings.TrimSpace(headers.Get("X-Cursor-Response-Timestamp"))
	timestamp, err := strconv.ParseInt(timestampText, 10, 64)
	if err != nil || absInt64(time.Now().Unix()-timestamp) > 120 {
		return errors.New("响应时间戳无效或已过期")
	}
	signature, err := base64.RawURLEncoding.DecodeString(strings.TrimSpace(headers.Get("X-Cursor-Response-Signature")))
	if err != nil || len(signature) != ed25519.SignatureSize {
		return errors.New("响应签名格式无效")
	}
	publicKey, err := base64.RawURLEncoding.DecodeString(licenseResponsePublicKeyText)
	if err != nil || len(publicKey) != ed25519.PublicKeySize {
		return errors.New("内置响应验签公钥无效")
	}
	sum := sha256.Sum256(rawBody)
	message := fmt.Sprintf("CURSOR-LICENSE-RESPONSE-V2\n%s\n%s\n%s", timestampText, responseID, hex.EncodeToString(sum[:]))
	if !ed25519.Verify(ed25519.PublicKey(publicKey), []byte(message), signature) {
		return errors.New("响应 Ed25519 签名不匹配")
	}
	return nil
}

func parseRetryAfter(value string) time.Duration {
	seconds, err := strconv.Atoi(strings.TrimSpace(value))
	if err != nil || seconds <= 0 {
		return 0
	}
	return time.Duration(seconds) * time.Second
}

func absInt64(value int64) int64 {
	if value < 0 {
		return -value
	}
	return value
}

func licenseTokenExpirySoon(value string, threshold time.Duration) bool {
	text := strings.TrimSpace(value)
	if text == "" {
		return true
	}
	for _, layout := range []string{time.RFC3339, "2006-01-02 15:04:05"} {
		if parsed, err := time.ParseInLocation(layout, text, time.Local); err == nil {
			return time.Until(parsed) <= threshold
		}
	}
	return true
}

func applyLicenseV2Tokens(state *cursorLicenseState, data map[string]any) error {
	if state == nil {
		return errors.New("授权状态未初始化")
	}
	accessToken := stringFromMap(data, "access_token")
	if accessToken == "" {
		accessToken = stringFromMap(data, "license_token")
	}
	refreshToken := stringFromMap(data, "refresh_token")
	if accessToken == "" {
		accessToken = strings.TrimSpace(state.AccessToken)
	}
	if refreshToken == "" {
		refreshToken = strings.TrimSpace(state.RefreshToken)
	}
	if accessToken == "" || refreshToken == "" {
		return errors.New("授权服务器未返回完整的 v2 双 token")
	}
	state.ProtocolVersion = licenseProtocolVersion
	state.AccessToken = accessToken
	state.LicenseToken = accessToken
	if value := stringFromMap(data, "access_token_expires_at"); value != "" {
		state.AccessTokenExpiresAt = value
	}
	state.RefreshToken = refreshToken
	if value := stringFromMap(data, "refresh_token_expires_at"); value != "" {
		state.RefreshTokenExpiresAt = value
	}
	state.ResponseSigningKeyID = licenseResponseSigningKeyID
	return nil
}

func (s *ProxyService) refreshLicenseV2(ctx context.Context, state cursorLicenseState) (cursorLicenseState, error) {
	refreshToken := strings.TrimSpace(state.RefreshToken)
	if refreshToken == "" {
		return state, errors.New("授权 refresh token 不存在，请重新激活")
	}
	deviceID := strings.TrimSpace(state.DeviceID)
	if deviceID == "" {
		return state, errors.New("授权设备 ID 不存在，请重新激活")
	}
	version := appVersion()
	platform := runtime.GOOS
	payload := map[string]any{
		"refresh_token": refreshToken,
		"device_id":     deviceID,
		"app_version":   version,
		"platform":      platform,
	}
	data, err := s.callLicenseV2API(ctx, state, "/license/refresh", payload, "", refreshToken, deviceID, version, platform)
	if err != nil {
		return state, err
	}
	if stringFromMap(data, "access_token") == "" || stringFromMap(data, "refresh_token") == "" {
		return state, errors.New("授权服务器刷新响应缺少轮换后的双 token")
	}
	if err := applyLicenseV2Tokens(&state, data); err != nil {
		return state, err
	}
	state.SyncedAt = time.Now().Format(time.RFC3339)
	if err := saveCursorLicenseState(state); err != nil {
		return state, err
	}
	return state, nil
}
