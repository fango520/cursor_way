package cursor

import (
	"bufio"
	"os"
	"path/filepath"
	"regexp"
	"runtime"
	"sort"
	"strings"
	"time"
)

const cursorAgentRunModeLogMaxFiles = 12

var (
	cursorApprovalModePattern             = regexp.MustCompile(`"approvalMode"\s*:\s*"([^"]+)"`)
	cursorUserConfiguredPolicyTypePattern = regexp.MustCompile(`"userConfiguredPolicyType"\s*:\s*"([^"]+)"`)
)

type cursorLogFileInfo struct {
	path    string
	modTime time.Time
}

func readRecentCursorAgentExecLogs() cursorAgentExecLogSnapshot {
	var snapshot cursorAgentExecLogSnapshot
	logRoot := resolveCursorLogsRoot()
	if strings.TrimSpace(logRoot) == "" {
		return snapshot
	}

	files := collectCursorAgentRunModeLogFiles(logRoot)
	sort.Slice(files, func(i, j int) bool {
		return files[i].modTime.After(files[j].modTime)
	})
	if len(files) > cursorAgentRunModeLogMaxFiles {
		files = files[:cursorAgentRunModeLogMaxFiles]
	}
	sort.Slice(files, func(i, j int) bool {
		return files[i].modTime.Before(files[j].modTime)
	})

	for _, file := range files {
		scanCursorAgentRunModeLogFile(file, &snapshot)
	}
	return snapshot
}

func resolveCursorLogsRoot() string {
	homeDir, _ := os.UserHomeDir()
	switch runtime.GOOS {
	case "darwin":
		if homeDir == "" {
			return ""
		}
		return filepath.Join(homeDir, "Library", "Application Support", "Cursor", "logs")
	case "windows":
		appData := strings.TrimSpace(os.Getenv("APPDATA"))
		if appData == "" && homeDir != "" {
			appData = filepath.Join(homeDir, "AppData", "Roaming")
		}
		if appData == "" {
			return ""
		}
		return filepath.Join(appData, "Cursor", "logs")
	case "linux":
		configDir := strings.TrimSpace(os.Getenv("XDG_CONFIG_HOME"))
		if configDir == "" {
			if homeDir == "" {
				return ""
			}
			configDir = filepath.Join(homeDir, ".config")
		}
		return filepath.Join(configDir, "Cursor", "logs")
	default:
		return ""
	}
}

func collectCursorAgentRunModeLogFiles(root string) []cursorLogFileInfo {
	var files []cursorLogFileInfo
	_ = filepath.WalkDir(root, func(path string, entry os.DirEntry, err error) error {
		if err != nil || entry == nil || entry.IsDir() {
			return nil
		}
		name := entry.Name()
		if !strings.HasSuffix(strings.ToLower(name), ".log") {
			return nil
		}
		if !strings.Contains(name, "Cursor Agent Exec") &&
			!strings.Contains(name, "Cursor Structured Logs") &&
			!strings.EqualFold(name, "exthost.log") &&
			!strings.EqualFold(name, "renderer.log") {
			return nil
		}
		info, statErr := entry.Info()
		if statErr != nil {
			return nil
		}
		files = append(files, cursorLogFileInfo{path: path, modTime: info.ModTime()})
		return nil
	})
	return files
}

func scanCursorAgentRunModeLogFile(file cursorLogFileInfo, snapshot *cursorAgentExecLogSnapshot) {
	handle, err := os.Open(file.path)
	if err != nil {
		return
	}
	defer handle.Close()

	scanner := bufio.NewScanner(handle)
	buffer := make([]byte, 0, 64*1024)
	scanner.Buffer(buffer, 1024*1024)
	for scanner.Scan() {
		line := scanner.Text()
		if strings.Contains(line, "SandboxUnsupportedError") ||
			strings.Contains(line, "Sandbox policy 'workspace_readwrite' is not supported") {
			snapshot.RecentSandboxUnsupportedError = true
		}
		approvalMode := firstRegexpSubmatch(cursorApprovalModePattern, line)
		policyType := firstRegexpSubmatch(cursorUserConfiguredPolicyTypePattern, line)
		if approvalMode == "" && policyType == "" {
			continue
		}
		if approvalMode != "" {
			snapshot.ApprovalMode = approvalMode
		}
		if policyType != "" {
			snapshot.UserConfiguredPolicyType = policyType
		}
		snapshot.LatestLogPath = file.path
		snapshot.LatestLogTime = file.modTime
	}
}

func firstRegexpSubmatch(pattern *regexp.Regexp, value string) string {
	matches := pattern.FindStringSubmatch(value)
	if len(matches) < 2 {
		return ""
	}
	return strings.TrimSpace(matches[1])
}
