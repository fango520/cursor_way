package cursor

import (
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"

	"cursor/internal/appdata"
	"cursor/internal/logger"
)

type cursorSettingsBackup struct {
	Version int                                 `json:"version,omitempty"`
	Exists  bool                                `json:"exists"`
	Mode    uint32                              `json:"mode"`
	Data    []byte                              `json:"data,omitempty"`
	Values  map[string]cursorSettingBackupValue `json:"values,omitempty"`
}

type cursorSettingBackupValue struct {
	Present bool            `json:"present"`
	Value   json.RawMessage `json:"value,omitempty"`
}

const cursorSettingsBackupVersion = 2

type nodeExtraCABackup struct {
	Version      int    `json:"version"`
	ProcessSet   bool   `json:"process_set"`
	ProcessValue string `json:"process_value,omitempty"`
	LaunchdSet   bool   `json:"launchd_set"`
	LaunchdValue string `json:"launchd_value,omitempty"`
}

const nodeExtraCABackupVersion = 1

// injectedCursorSettingsKeys 表示当前模块中的 injectedCursorSettingsKeys 状态值。
var injectedCursorSettingsKeys = []string{
	"http.proxy",
	"http.proxyKerberosServicePrincipal",
	"http.proxySupport",
	"cursor.general.disableHttp2",
	"http.experimental.systemCertificatesV2",
}

// EnsureCACertFile 用于处理与 EnsureCACertFile 相关的逻辑。
func EnsureCACertFile(certPEM []byte, currentPath string) (string, error) {
	certPath := appdata.CACertFilePath()
	if samePath(strings.TrimSpace(currentPath), certPath) {
		if _, err := os.Stat(certPath); err == nil {
			logger.Infof("ensureCACertFile: reusing path=%s", certPath)
			return certPath, nil
		}
	}

	if err := os.MkdirAll(filepath.Dir(certPath), 0o700); err != nil {
		return "", fmt.Errorf("创建证书配置目录失败: %w", err)
	}

	if existing, err := os.ReadFile(certPath); err == nil && bytes.Equal(existing, certPEM) {
		logger.Infof("ensureCACertFile: unchanged path=%s", certPath)
		return certPath, nil
	} else if err != nil && !errors.Is(err, os.ErrNotExist) {
		return "", fmt.Errorf("读取内置 CA 证书失败: %w", err)
	}

	if err := os.WriteFile(certPath, certPEM, 0o600); err != nil {
		return "", fmt.Errorf("写入内置 CA 证书失败: %w", err)
	}
	sum := sha256.Sum256(certPEM)
	logger.Infof(
		"ensureCACertFile: wrote path=%s sha256=%s size=%d",
		certPath,
		strings.ToUpper(hex.EncodeToString(sum[:])),
		len(certPEM),
	)
	return certPath, nil
}

func samePath(left string, right string) bool {
	if strings.TrimSpace(left) == "" || strings.TrimSpace(right) == "" {
		return false
	}
	return filepath.Clean(left) == filepath.Clean(right)
}

// SetSystemNodeExtraCACerts 用于处理与 SetSystemNodeExtraCACerts 相关的逻辑。
func SetSystemNodeExtraCACerts(caCertPath string) error {
	caCertPath = strings.TrimSpace(caCertPath)
	if caCertPath == "" {
		return errors.New("CA 证书路径为空")
	}

	switch runtime.GOOS {
	case "darwin":
		if err := setDarwinNodeExtraCACerts(caCertPath); err != nil {
			return err
		}
	case "linux":
		// Linux 发行版环境变量持久化方式差异较大，这里先确保当前进程生效。
		if err := os.Setenv("NODE_EXTRA_CA_CERTS", caCertPath); err != nil {
			return fmt.Errorf("设置进程环境变量失败: %w", err)
		}
		logger.Infof("setSystemNodeExtraCACerts: linux detected, applied to current process only")
	default:
		return fmt.Errorf("不支持的系统: %s", runtime.GOOS)
	}

	logger.Infof("setSystemNodeExtraCACerts: NODE_EXTRA_CA_CERTS=%s", caCertPath)
	return nil
}

// ClearSystemNodeExtraCACerts 用于处理与 ClearSystemNodeExtraCACerts 相关的逻辑。
func ClearSystemNodeExtraCACerts() error {
	switch runtime.GOOS {
	case "darwin":
		if err := restoreDarwinNodeExtraCACerts(); err != nil {
			return err
		}
	case "linux":
		if err := os.Unsetenv("NODE_EXTRA_CA_CERTS"); err != nil {
			return fmt.Errorf("清理进程环境变量失败: %w", err)
		}
		logger.Infof("clearSystemNodeExtraCACerts: linux detected, cleared in current process only")
	default:
		return fmt.Errorf("不支持的系统: %s", runtime.GOOS)
	}

	logger.Infof("clearSystemNodeExtraCACerts: NODE_EXTRA_CA_CERTS cleared")
	return nil
}

func setDarwinNodeExtraCACerts(caCertPath string) error {
	backup, created, err := loadOrCreateNodeExtraCABackup()
	if err != nil {
		return err
	}
	if err := os.Setenv("NODE_EXTRA_CA_CERTS", caCertPath); err != nil {
		return fmt.Errorf("设置进程环境变量失败: %w", err)
	}
	out, launchErr := exec.Command("launchctl", "setenv", "NODE_EXTRA_CA_CERTS", caCertPath).CombinedOutput()
	if launchErr == nil {
		return nil
	}
	rollbackErr := errors.Join(
		restoreProcessNodeExtraCA(backup),
		restoreLaunchdNodeExtraCA(backup),
	)
	if created && rollbackErr == nil {
		_ = os.Remove(appdata.NodeExtraCABackupPath())
	}
	return errors.Join(
		fmt.Errorf("写入 macOS 用户环境变量失败: %v: %s", launchErr, strings.TrimSpace(string(out))),
		rollbackErr,
	)
}

func restoreDarwinNodeExtraCACerts() error {
	backupPath := appdata.NodeExtraCABackupPath()
	backup, found, err := loadNodeExtraCABackup(backupPath)
	if err != nil {
		return err
	}
	if !found {
		backup = nodeExtraCABackup{Version: nodeExtraCABackupVersion}
	}
	restoreErr := errors.Join(
		restoreLaunchdNodeExtraCA(backup),
		restoreProcessNodeExtraCA(backup),
	)
	if restoreErr != nil {
		return restoreErr
	}
	if found {
		if err := os.Remove(backupPath); err != nil && !errors.Is(err, os.ErrNotExist) {
			return fmt.Errorf("删除 macOS 环境变量备份失败: %w", err)
		}
	}
	return nil
}

func loadOrCreateNodeExtraCABackup() (nodeExtraCABackup, bool, error) {
	backupPath := appdata.NodeExtraCABackupPath()
	if backup, found, err := loadNodeExtraCABackup(backupPath); found || err != nil {
		return backup, false, err
	}
	backup := nodeExtraCABackup{Version: nodeExtraCABackupVersion}
	backup.ProcessValue, backup.ProcessSet = os.LookupEnv("NODE_EXTRA_CA_CERTS")
	out, err := exec.Command("launchctl", "getenv", "NODE_EXTRA_CA_CERTS").CombinedOutput()
	if err != nil {
		// launchctl may return a non-zero status with no output when the
		// variable is unset. Treat that case as an absent value, but preserve
		// diagnostics for real command failures.
		if strings.TrimSpace(string(out)) != "" {
			return nodeExtraCABackup{}, false, fmt.Errorf("读取 macOS 用户环境变量失败: %v: %s", err, strings.TrimSpace(string(out)))
		}
	}
	backup.LaunchdValue = strings.TrimSpace(string(out))
	backup.LaunchdSet = backup.LaunchdValue != ""
	if err := os.MkdirAll(filepath.Dir(backupPath), 0o700); err != nil {
		return nodeExtraCABackup{}, false, fmt.Errorf("创建 macOS 环境变量备份目录失败: %w", err)
	}
	payload, err := json.Marshal(backup)
	if err != nil {
		return nodeExtraCABackup{}, false, fmt.Errorf("序列化 macOS 环境变量备份失败: %w", err)
	}
	if err := os.WriteFile(backupPath, payload, 0o600); err != nil {
		return nodeExtraCABackup{}, false, fmt.Errorf("保存 macOS 环境变量备份失败: %w", err)
	}
	return backup, true, nil
}

func loadNodeExtraCABackup(path string) (nodeExtraCABackup, bool, error) {
	payload, err := os.ReadFile(path)
	if err != nil {
		if errors.Is(err, os.ErrNotExist) {
			return nodeExtraCABackup{}, false, nil
		}
		return nodeExtraCABackup{}, false, fmt.Errorf("读取 macOS 环境变量备份失败: %w", err)
	}
	var backup nodeExtraCABackup
	if err := json.Unmarshal(payload, &backup); err != nil {
		return nodeExtraCABackup{}, true, fmt.Errorf("解析 macOS 环境变量备份失败: %w", err)
	}
	if backup.Version != nodeExtraCABackupVersion {
		return nodeExtraCABackup{}, true, fmt.Errorf("macOS 环境变量备份版本不受支持: %d", backup.Version)
	}
	return backup, true, nil
}

func restoreProcessNodeExtraCA(backup nodeExtraCABackup) error {
	if backup.ProcessSet {
		return os.Setenv("NODE_EXTRA_CA_CERTS", backup.ProcessValue)
	}
	return os.Unsetenv("NODE_EXTRA_CA_CERTS")
}

func restoreLaunchdNodeExtraCA(backup nodeExtraCABackup) error {
	args := []string{"unsetenv", "NODE_EXTRA_CA_CERTS"}
	if backup.LaunchdSet {
		args = []string{"setenv", "NODE_EXTRA_CA_CERTS", backup.LaunchdValue}
	}
	out, err := exec.Command("launchctl", args...).CombinedOutput()
	if err != nil {
		return fmt.Errorf("恢复 macOS 用户环境变量失败: %v: %s", err, strings.TrimSpace(string(out)))
	}
	return nil
}

// WriteUserProxySettings 用于处理与 WriteUserProxySettings 相关的逻辑。
func WriteUserProxySettings(proxyURL string) error {
	proxyURL = strings.TrimSpace(proxyURL)
	if proxyURL == "" {
		return errors.New("代理地址为空")
	}

	settingsPath, err := resolveCursorSettingsPath()
	if err != nil {
		return err
	}
	if err := os.MkdirAll(filepath.Dir(settingsPath), 0o755); err != nil {
		return fmt.Errorf("创建 Cursor 配置目录失败: %w", err)
	}
	settings := make(map[string]any)
	settingsExists := false
	settingsMode := os.FileMode(0o644)
	data, err := os.ReadFile(settingsPath)
	if err != nil {
		if !errors.Is(err, os.ErrNotExist) {
			return fmt.Errorf("读取 Cursor 配置失败: %w", err)
		}
	} else {
		settingsExists = true
		settingsMode = fileModeOrDefault(settingsPath, settingsMode)
	}
	if len(bytes.TrimSpace(data)) > 0 {
		parsed, err := decodeCursorSettingsJSONC(data)
		if err != nil {
			return fmt.Errorf("解析 Cursor 配置失败，未修改原文件: %w", err)
		}
		settings = parsed
	}
	if err := backupCursorSettings(settingsExists, settingsMode, settings); err != nil {
		return err
	}

	settings["http.proxy"] = proxyURL
	settings["http.proxyKerberosServicePrincipal"] = proxyURL
	settings["http.proxySupport"] = "on"
	settings["cursor.general.disableHttp2"] = true
	settings["http.experimental.systemCertificatesV2"] = true

	encoded, err := json.MarshalIndent(settings, "", "  ")
	if err != nil {
		return fmt.Errorf("序列化 Cursor 配置失败: %w", err)
	}
	encoded = append(encoded, '\n')

	if len(bytes.TrimSpace(data)) > 0 && bytes.Equal(data, encoded) {
		logger.Infof("writeCursorUserProxySettings: unchanged path=%s proxy=%s", settingsPath, proxyURL)
		return nil
	}

	if err := writeCursorSettingsFile(settingsPath, encoded, settingsMode); err != nil {
		return fmt.Errorf("保存 Cursor 配置失败: %w", err)
	}

	logger.Infof("writeCursorUserProxySettings: path=%s proxy=%s", settingsPath, proxyURL)
	return nil
}

// ClearUserProxySettings 用于处理与 ClearUserProxySettings 相关的逻辑。
func ClearUserProxySettings() error {
	settingsPath, err := resolveCursorSettingsPath()
	if err != nil {
		return err
	}
	if restored, restoreErr := restoreCursorSettings(settingsPath); restored {
		return restoreErr
	}

	data, err := os.ReadFile(settingsPath)
	if err != nil {
		if errors.Is(err, os.ErrNotExist) {
			return nil
		}
		return fmt.Errorf("读取 Cursor 配置失败: %w", err)
	}
	if len(bytes.TrimSpace(data)) == 0 {
		return nil
	}
	settingsMode := fileModeOrDefault(settingsPath, 0o644)

	settings := make(map[string]any)
	parsed, err := decodeCursorSettingsJSONC(data)
	if err != nil {
		return fmt.Errorf("解析 Cursor 配置失败: %w", err)
	}
	settings = parsed

	changed := false
	for _, key := range injectedCursorSettingsKeys {
		if _, exists := settings[key]; exists {
			delete(settings, key)
			changed = true
		}
	}
	if !changed {
		return nil
	}

	encoded, err := json.MarshalIndent(settings, "", "  ")
	if err != nil {
		return fmt.Errorf("序列化 Cursor 配置失败: %w", err)
	}
	encoded = append(encoded, '\n')

	if err := writeCursorSettingsFile(settingsPath, encoded, settingsMode); err != nil {
		return fmt.Errorf("保存 Cursor 配置失败: %w", err)
	}

	logger.Infof("clearCursorUserProxySettings: path=%s", settingsPath)
	return nil
}

func backupCursorSettings(settingsExists bool, settingsMode os.FileMode, settings map[string]any) error {
	backupPath := appdata.CursorSettingsBackupPath()
	if _, err := os.Stat(backupPath); err == nil {
		return nil
	} else if !errors.Is(err, os.ErrNotExist) {
		return fmt.Errorf("检查 Cursor 配置备份失败: %w", err)
	}

	backup := cursorSettingsBackup{
		Version: cursorSettingsBackupVersion,
		Exists:  settingsExists,
		Mode:    uint32(settingsMode.Perm()),
		Values:  make(map[string]cursorSettingBackupValue, len(injectedCursorSettingsKeys)),
	}
	for _, key := range injectedCursorSettingsKeys {
		value, present := settings[key]
		entry := cursorSettingBackupValue{Present: present}
		if present {
			encoded, err := json.Marshal(value)
			if err != nil {
				return fmt.Errorf("备份 Cursor 配置项 %s 失败: %w", key, err)
			}
			entry.Value = encoded
		}
		backup.Values[key] = entry
	}
	if err := os.MkdirAll(filepath.Dir(backupPath), 0o700); err != nil {
		return fmt.Errorf("创建 Cursor 配置备份目录失败: %w", err)
	}
	payload, err := json.Marshal(backup)
	if err != nil {
		return fmt.Errorf("序列化 Cursor 配置备份失败: %w", err)
	}
	if err := os.WriteFile(backupPath, payload, 0o600); err != nil {
		return fmt.Errorf("保存 Cursor 配置备份失败: %w", err)
	}
	return nil
}

func restoreCursorSettings(settingsPath string) (bool, error) {
	backupPath := appdata.CursorSettingsBackupPath()
	payload, err := os.ReadFile(backupPath)
	if err != nil {
		if errors.Is(err, os.ErrNotExist) {
			return false, nil
		}
		return true, fmt.Errorf("读取 Cursor 配置备份失败: %w", err)
	}
	var backup cursorSettingsBackup
	if err := json.Unmarshal(payload, &backup); err != nil {
		return true, fmt.Errorf("解析 Cursor 配置备份失败: %w", err)
	}
	if backup.Version < cursorSettingsBackupVersion {
		return true, restoreLegacyCursorSettings(settingsPath, backupPath, backup)
	}

	settings := make(map[string]any)
	data, readErr := os.ReadFile(settingsPath)
	if readErr != nil {
		if !errors.Is(readErr, os.ErrNotExist) {
			return true, fmt.Errorf("读取当前 Cursor 配置失败: %w", readErr)
		}
	} else if len(bytes.TrimSpace(data)) > 0 {
		parsed, parseErr := decodeCursorSettingsJSONC(data)
		if parseErr != nil {
			return true, fmt.Errorf("解析当前 Cursor 配置失败，未覆盖原文件: %w", parseErr)
		}
		settings = parsed
	}

	for _, key := range injectedCursorSettingsKeys {
		entry, ok := backup.Values[key]
		if !ok || !entry.Present {
			delete(settings, key)
			continue
		}
		var value any
		if err := json.Unmarshal(entry.Value, &value); err != nil {
			return true, fmt.Errorf("恢复 Cursor 配置项 %s 失败: %w", key, err)
		}
		settings[key] = value
	}

	if !backup.Exists && len(settings) == 0 {
		if err := os.Remove(settingsPath); err != nil && !errors.Is(err, os.ErrNotExist) {
			return true, fmt.Errorf("清理 Cursor 配置失败: %w", err)
		}
	} else {
		encoded, err := json.MarshalIndent(settings, "", "  ")
		if err != nil {
			return true, fmt.Errorf("序列化 Cursor 配置失败: %w", err)
		}
		encoded = append(encoded, '\n')
		mode := os.FileMode(backup.Mode)
		if mode == 0 {
			mode = fileModeOrDefault(settingsPath, 0o644)
		}
		if err := writeCursorSettingsFile(settingsPath, encoded, mode); err != nil {
			return true, fmt.Errorf("恢复 Cursor 配置失败: %w", err)
		}
	}
	if err := removeCursorSettingsBackup(backupPath); err != nil {
		return true, err
	}
	logger.Infof("restoreCursorUserProxySettings: merged path=%s", settingsPath)
	return true, nil
}

func restoreLegacyCursorSettings(settingsPath string, backupPath string, backup cursorSettingsBackup) error {
	if backup.Exists {
		mode := os.FileMode(backup.Mode)
		if mode == 0 {
			mode = 0o644
		}
		if err := writeCursorSettingsFile(settingsPath, backup.Data, mode); err != nil {
			return fmt.Errorf("恢复旧版 Cursor 配置失败: %w", err)
		}
	} else if err := os.Remove(settingsPath); err != nil && !errors.Is(err, os.ErrNotExist) {
		return fmt.Errorf("清理 Cursor 配置失败: %w", err)
	}
	if err := removeCursorSettingsBackup(backupPath); err != nil {
		return err
	}
	logger.Infof("restoreCursorUserProxySettings: restored legacy backup path=%s", settingsPath)
	return nil
}

func removeCursorSettingsBackup(backupPath string) error {
	if err := os.Remove(backupPath); err != nil && !errors.Is(err, os.ErrNotExist) {
		return fmt.Errorf("删除 Cursor 配置备份失败: %w", err)
	}
	return nil
}

func fileModeOrDefault(path string, fallback os.FileMode) os.FileMode {
	if info, err := os.Stat(path); err == nil {
		if mode := info.Mode().Perm(); mode != 0 {
			return mode
		}
	}
	return fallback
}

func writeCursorSettingsFile(settingsPath string, data []byte, mode os.FileMode) error {
	if mode == 0 {
		mode = 0o644
	}
	tempFile, err := os.CreateTemp(filepath.Dir(settingsPath), ".cursor-way-settings-*")
	if err != nil {
		return err
	}
	tempPath := tempFile.Name()
	defer func() {
		_ = tempFile.Close()
		_ = os.Remove(tempPath)
	}()
	if err := tempFile.Chmod(mode.Perm()); err != nil {
		return err
	}
	if _, err := tempFile.Write(data); err != nil {
		return err
	}
	if err := tempFile.Sync(); err != nil {
		return err
	}
	if err := tempFile.Close(); err != nil {
		return err
	}
	return os.Rename(tempPath, settingsPath)
}

// resolveCursorSettingsPath 用于处理与 resolveCursorSettingsPath 相关的逻辑。
func resolveCursorSettingsPath() (string, error) {
	homeDir, err := os.UserHomeDir()
	if err != nil {
		return "", fmt.Errorf("获取用户目录失败: %w", err)
	}

	switch runtime.GOOS {
	case "darwin":
		return filepath.Join(homeDir, "Library", "Application Support", "Cursor", "User", "settings.json"), nil
	case "windows":
		appData := os.Getenv("APPDATA")
		if strings.TrimSpace(appData) == "" {
			appData = filepath.Join(homeDir, "AppData", "Roaming")
		}
		return filepath.Join(appData, "Cursor", "User", "settings.json"), nil
	case "linux":
		configDir := os.Getenv("XDG_CONFIG_HOME")
		if strings.TrimSpace(configDir) == "" {
			configDir = filepath.Join(homeDir, ".config")
		}
		return filepath.Join(configDir, "Cursor", "User", "settings.json"), nil
	default:
		return "", fmt.Errorf("不支持的系统: %s", runtime.GOOS)
	}
}

// decodeCursorSettingsJSONC 用于处理与 decodeCursorSettingsJSONC 相关的逻辑。
func decodeCursorSettingsJSONC(data []byte) (map[string]any, error) {
	result := make(map[string]any)
	normalized, err := normalizeJSONC(data)
	if err != nil {
		return nil, err
	}
	normalized = bytes.TrimSpace(normalized)
	if len(normalized) == 0 {
		return result, nil
	}
	if err := json.Unmarshal(normalized, &result); err != nil {
		return nil, err
	}
	return result, nil
}

// normalizeJSONC 用于处理与 normalizeJSONC 相关的逻辑。
func normalizeJSONC(data []byte) ([]byte, error) {
	if len(data) >= 3 && data[0] == 0xEF && data[1] == 0xBB && data[2] == 0xBF {
		data = data[3:]
	}
	withoutComments, err := stripJSONCComments(data)
	if err != nil {
		return nil, err
	}
	return stripJSONCTrailingCommas(withoutComments), nil
}

// stripJSONCComments 用于处理与 stripJSONCComments 相关的逻辑。
func stripJSONCComments(data []byte) ([]byte, error) {
	out := make([]byte, 0, len(data))
	inString := false
	inLineComment := false
	inBlockComment := false
	escaped := false

	for i := 0; i < len(data); i++ {
		ch := data[i]

		if inLineComment {
			if ch == '\n' {
				inLineComment = false
				out = append(out, ch)
			}
			continue
		}
		if inBlockComment {
			if ch == '*' && i+1 < len(data) && data[i+1] == '/' {
				inBlockComment = false
				i++
				continue
			}
			if ch == '\n' {
				out = append(out, ch)
			}
			continue
		}
		if inString {
			out = append(out, ch)
			if escaped {
				escaped = false
				continue
			}
			if ch == '\\' {
				escaped = true
				continue
			}
			if ch == '"' {
				inString = false
			}
			continue
		}

		if ch == '"' {
			inString = true
			out = append(out, ch)
			continue
		}
		if ch == '/' && i+1 < len(data) {
			next := data[i+1]
			if next == '/' {
				inLineComment = true
				i++
				continue
			}
			if next == '*' {
				inBlockComment = true
				i++
				continue
			}
		}
		out = append(out, ch)
	}

	if inBlockComment {
		return nil, errors.New("JSONC 块注释未闭合")
	}
	return out, nil
}

// stripJSONCTrailingCommas 用于处理与 stripJSONCTrailingCommas 相关的逻辑。
func stripJSONCTrailingCommas(data []byte) []byte {
	out := make([]byte, 0, len(data))
	inString := false
	escaped := false

	for i := 0; i < len(data); i++ {
		ch := data[i]
		if inString {
			out = append(out, ch)
			if escaped {
				escaped = false
				continue
			}
			if ch == '\\' {
				escaped = true
				continue
			}
			if ch == '"' {
				inString = false
			}
			continue
		}

		if ch == '"' {
			inString = true
			out = append(out, ch)
			continue
		}

		if ch == ',' {
			j := i + 1
			for j < len(data) && isJSONWhitespace(data[j]) {
				j++
			}
			if j < len(data) && (data[j] == '}' || data[j] == ']') {
				continue
			}
		}

		out = append(out, ch)
	}

	return out
}

// isJSONWhitespace 用于处理与 isJSONWhitespace 相关的逻辑。
func isJSONWhitespace(ch byte) bool {
	return ch == ' ' || ch == '\t' || ch == '\r' || ch == '\n'
}

// ProxyURLFromListenAddr 用于处理与 ProxyURLFromListenAddr 相关的逻辑。
func ProxyURLFromListenAddr(listenAddr string) string {
	addr := strings.TrimSpace(listenAddr)
	if addr == "" {
		return "http://127.0.0.1:8080"
	}

	// :8189 -> 127.0.0.1:8189
	if strings.HasPrefix(addr, ":") {
		return "http://127.0.0.1" + addr
	}

	host, port, err := net.SplitHostPort(addr)
	if err == nil {
		if host == "" || host == "0.0.0.0" || host == "::" || host == "[::]" {
			host = "127.0.0.1"
		}
		return "http://" + net.JoinHostPort(host, port)
	}

	return "http://" + addr
}
