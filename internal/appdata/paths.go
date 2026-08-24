package appdata

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
)

const (
	// Keep Cursor Way's private state separate from the upstream cursor-byok
	// application and from older local-assistant builds.
	appDirName = ".cursor-way"
)

var legacyAppDirNames = []string{".cursor-local-assistant-v2", ".cursor-local-assistant"}

// RootDir 返回应用配置根目录。
func RootDir() string {
	return appRootDir(appDirName)
}

func appRootDir(dirName string) string {
	homeDir, err := os.UserHomeDir()
	if err != nil || strings.TrimSpace(homeDir) == "" {
		return dirName
	}
	return filepath.Join(homeDir, dirName)
}

func legacyRootDirs() []string {
	roots := make([]string, 0, len(legacyAppDirNames))
	for _, name := range legacyAppDirNames {
		if root := appRootDir(name); root != RootDir() {
			roots = append(roots, root)
		}
	}
	return roots
}

// ConfigFilePath 返回统一用户配置文件路径。
func ConfigFilePath() string {
	return filepath.Join(RootDir(), "config.yaml")
}

func DataRootPath() string {
	return filepath.Join(RootDir(), "data")
}

func HistoryRootPath() string {
	return filepath.Join(RootDir(), "history")
}

func UsageFilePath() string {
	token := CurrentUsageCacheToken()
	if strings.TrimSpace(token) == "" {
		return ""
	}
	return UsageFilePathForLicenseToken(token)
}

func UsageFilePathForLicenseToken(token string) string {
	trimmed := strings.TrimSpace(token)
	if trimmed == "" {
		return ""
	}
	sum := sha256.Sum256([]byte(trimmed))
	return filepath.Join(HistoryRootPath(), "usage", hex.EncodeToString(sum[:16]), "usage.json")
}

// LegacyUsageFilePath 返回旧版全局 usage.json 路径。
// 迁移阶段用于兜底读取历史数据，避免切换到按卡密分桶后出现“历史数据消失”。
func LegacyUsageFilePath() string {
	return filepath.Join(HistoryRootPath(), "usage.json")
}

func LicenseStateFilePath() string {
	return filepath.Join(DataRootPath(), "license.json")
}

func CurrentLicenseToken() string {
	return CurrentUsageCacheToken()
}

func CurrentUsageCacheToken() string {
	body, err := os.ReadFile(LicenseStateFilePath())
	if err != nil {
		return ""
	}
	var state struct {
		LicenseToken    string `json:"license_token"`
		UsageCacheToken string `json:"usage_cache_token"`
	}
	if err := json.Unmarshal(body, &state); err != nil {
		return ""
	}
	if token := strings.TrimSpace(state.UsageCacheToken); token != "" {
		return token
	}
	return strings.TrimSpace(state.LicenseToken)
}

func AdsRootPath() string {
	return filepath.Join(DataRootPath(), "ads")
}

func CodebaseIndexRootPath() string {
	return filepath.Join(DataRootPath(), "codebase-index")
}

func DocsIndexRootPath() string {
	return filepath.Join(DataRootPath(), "docs-index")
}

func RulesRootPath() string {
	return filepath.Join(RootDir(), "rules")
}

// LogsRootPath 返回统一日志根目录路径。
func LogsRootPath() string {
	return filepath.Join(RootDir(), "logs")
}

// CACertFilePath 返回注入给宿主的 CA 文件路径。
func CACertFilePath() string {
	return filepath.Join(DataRootPath(), "ca.crt")
}

// CAKeyFilePath stores the root CA private key for this installation only.
func CAKeyFilePath() string {
	return filepath.Join(DataRootPath(), "ca.key")
}

// CursorSettingsBackupPath stores the host Cursor settings that Cursor Way
// temporarily replaces while its proxy is running.
func CursorSettingsBackupPath() string {
	return filepath.Join(DataRootPath(), "cursor-settings-backup.json")
}

// NodeExtraCABackupPath stores the macOS launchd/process environment that is
// temporarily replaced while Cursor Way is running.
func NodeExtraCABackupPath() string {
	return filepath.Join(DataRootPath(), "node-extra-ca-backup.json")
}
