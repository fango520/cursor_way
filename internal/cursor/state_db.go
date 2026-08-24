package cursor

import (
	"context"
	"database/sql"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"sort"
	"strings"
	"time"

	"cursor/internal/logger"

	_ "modernc.org/sqlite"
)

const (
	cursorStateMembershipType      = "ultra"
	cursorStateSubscriptionStatus  = "active"
	cursorStateDefaultSignUpType   = "Google"
	cursorStateSQLiteBusyTimeoutMS = 2000
	cursorStateDBRelativePath      = "Cursor/User/globalStorage/state.vscdb"
	cursorStateDarwinRelativePath  = "Library/Application Support/Cursor/User/globalStorage/state.vscdb"
	cursorStateLinuxRelativePath   = ".config/Cursor/User/globalStorage/state.vscdb"
	cursorStateStatsigBootstrapKey = "workbench.experiments.statsigBootstrap"
	cursorStateSandboxAutoRunKey   = "cursor/sandboxAutoRunSettingEnabled"
	cursorStateApplicationUserKey  = "src.vs.platform.reactivestorage.browser.reactiveStorageServiceImpl.persistentStorage.applicationUser"
	cursorStateRunEverythingKey    = "composerState.yoloEnableRunEverything"
)

var cursorStateDisabledStatsigGates = []string{
	"decompose_always_local_ext_host",
	"cursor_extensions_isolation_v2",
}

var cursorStateEnabledStatsigGates = []string{
	"disable_network_change_monitor_local",
}

// InjectCursorUserInfo synchronizes the Cursor user-level auth cache used by the
// Settings page. It does not modify the installed Cursor app bundle.
func InjectCursorUserInfo(email, token string) error {
	stateDBPath, err := resolveCursorStateDBPath()
	if err != nil {
		return err
	}
	if err := os.MkdirAll(filepath.Dir(stateDBPath), 0o755); err != nil {
		return fmt.Errorf("创建 Cursor 状态目录失败: %w", err)
	}

	values := buildCursorAuthStateValues(email, token)
	if err := syncCursorAuthStateDB(stateDBPath, values); err != nil {
		return fmt.Errorf("同步 Cursor 状态库失败 path=%s: %w", stateDBPath, err)
	}

	logger.Infof(
		"injectCursorUserInfo synced path=%s email=%s membership=%s subscription=%s disabled_statsig_gates=%s",
		stateDBPath,
		values["cursorAuth/cachedEmail"],
		values["cursorAuth/stripeMembershipType"],
		values["cursorAuth/stripeSubscriptionStatus"],
		strings.Join(cursorStateDisabledStatsigGates, ","),
	)
	return nil
}

func buildCursorAuthStateValues(email, token string) map[string]string {
	email = strings.TrimSpace(email)
	token = strings.TrimSpace(token)

	return map[string]string{
		"cursorAuth/accessToken":              token,
		"cursorAuth/cachedEmail":              email,
		"cursorAuth/cachedSignUpType":         cursorStateDefaultSignUpType,
		"cursorAuth/refreshToken":             token,
		"cursorAuth/stripeMembershipType":     cursorStateMembershipType,
		"cursorAuth/stripeSubscriptionStatus": cursorStateSubscriptionStatus,
	}
}

func syncCursorAuthStateDB(path string, values map[string]string) error {
	db, err := sql.Open("sqlite", path)
	if err != nil {
		return err
	}
	defer db.Close()
	db.SetMaxOpenConns(1)
	db.SetMaxIdleConns(1)

	ctx := context.Background()
	if _, err := db.ExecContext(ctx, fmt.Sprintf("PRAGMA busy_timeout = %d", cursorStateSQLiteBusyTimeoutMS)); err != nil {
		return err
	}
	if _, err := db.ExecContext(ctx, "CREATE TABLE IF NOT EXISTS ItemTable (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB)"); err != nil {
		return err
	}

	tx, err := db.BeginTx(ctx, &sql.TxOptions{})
	if err != nil {
		return err
	}
	committed := false
	defer func() {
		if !committed {
			_ = tx.Rollback()
		}
	}()

	keys := make([]string, 0, len(values))
	for key := range values {
		keys = append(keys, key)
	}
	sort.Strings(keys)

	stmt, err := tx.PrepareContext(ctx, "INSERT OR REPLACE INTO ItemTable(key, value) VALUES(?, ?)")
	if err != nil {
		return err
	}
	defer stmt.Close()

	for _, key := range keys {
		if _, err := stmt.ExecContext(ctx, key, values[key]); err != nil {
			return err
		}
	}

	if err := disableCursorStatsigGates(ctx, tx); err != nil {
		return err
	}

	if err := tx.Commit(); err != nil {
		return err
	}
	committed = true
	return nil
}

func disableCursorStatsigGates(ctx context.Context, tx *sql.Tx) error {
	var raw []byte
	err := tx.QueryRowContext(ctx, "SELECT value FROM ItemTable WHERE key = ?", cursorStateStatsigBootstrapKey).Scan(&raw)
	if err != nil {
		if err == sql.ErrNoRows {
			return nil
		}
		return err
	}

	var payload map[string]any
	if err := json.Unmarshal(raw, &payload); err != nil {
		return fmt.Errorf("解析 Cursor Statsig bootstrap 失败: %w", err)
	}

	featureGates, _ := payload["feature_gates"].(map[string]any)
	if featureGates == nil {
		featureGates = map[string]any{}
		payload["feature_gates"] = featureGates
	}

	hashUsed, _ := payload["hash_used"].(string)
	for _, gate := range cursorStateDisabledStatsigGates {
		disableCursorStatsigGate(featureGates, gate)
		if strings.EqualFold(hashUsed, "djb2") {
			disableCursorStatsigGate(featureGates, cursorStateDJB2Hash(gate))
		}
	}
	for _, gate := range cursorStateEnabledStatsigGates {
		setCursorStatsigGate(featureGates, gate, true, "local_enabled")
		if strings.EqualFold(hashUsed, "djb2") {
			setCursorStatsigGate(featureGates, cursorStateDJB2Hash(gate), true, "local_enabled")
		}
	}

	updated, err := json.Marshal(payload)
	if err != nil {
		return fmt.Errorf("编码 Cursor Statsig bootstrap 失败: %w", err)
	}
	if _, err := tx.ExecContext(ctx, "UPDATE ItemTable SET value = ? WHERE key = ?", updated, cursorStateStatsigBootstrapKey); err != nil {
		return err
	}
	return nil
}

func disableCursorStatsigGate(featureGates map[string]any, key string) {
	gate, _ := featureGates[key].(map[string]any)
	if gate == nil {
		gate = map[string]any{
			"name":       key,
			"rule_id":    "local_disabled",
			"ruleID":     "local_disabled",
			"group_name": "local_disabled",
			"groupName":  "local_disabled",
			"id_type":    "userID",
			"idType":     "userID",
		}
		featureGates[key] = gate
	}
	gate["value"] = false
}

func setCursorStatsigGate(featureGates map[string]any, key string, value bool, rule string) {
	gate, _ := featureGates[key].(map[string]any)
	if gate == nil {
		gate = map[string]any{
			"name":       key,
			"rule_id":    rule,
			"ruleID":     rule,
			"group_name": rule,
			"groupName":  rule,
			"id_type":    "userID",
			"idType":     "userID",
		}
		featureGates[key] = gate
	}
	gate["value"] = value
	gate["rule_id"] = rule
	gate["ruleID"] = rule
}

func cursorStateDJB2Hash(value string) string {
	var hash uint32
	for _, b := range []byte(value) {
		hash = hash*31 + uint32(b)
	}
	return fmt.Sprintf("%d", hash)
}

func resolveCursorStateDBPath() (string, error) {
	homeDir, err := os.UserHomeDir()
	if err != nil {
		return "", fmt.Errorf("获取用户目录失败: %w", err)
	}

	switch runtime.GOOS {
	case "darwin":
		return filepath.Join(homeDir, filepath.FromSlash(cursorStateDarwinRelativePath)), nil
	case "windows":
		appData := strings.TrimSpace(os.Getenv("APPDATA"))
		if appData == "" {
			appData = filepath.Join(homeDir, "AppData", "Roaming")
		}
		return filepath.Join(appData, "Cursor", "User", "globalStorage", "state.vscdb"), nil
	case "linux":
		configDir := strings.TrimSpace(os.Getenv("XDG_CONFIG_HOME"))
		if configDir == "" {
			return filepath.Join(homeDir, filepath.FromSlash(cursorStateLinuxRelativePath)), nil
		}
		return filepath.Join(configDir, filepath.FromSlash(cursorStateDBRelativePath)), nil
	default:
		return "", fmt.Errorf("不支持的系统: %s", runtime.GOOS)
	}
}

// AgentRunModeStatus describes Cursor's Agent execution setting as seen from
// Cursor's user state DB and recent Agent Exec logs.
type AgentRunModeStatus struct {
	OS                            string `json:"os"`
	Detected                      bool   `json:"detected"`
	RunEverything                 bool   `json:"runEverything"`
	NeedsRunEverything            bool   `json:"needsRunEverything"`
	Source                        string `json:"source"`
	RunMode                       string `json:"runMode"`
	ApprovalMode                  string `json:"approvalMode"`
	UserConfiguredPolicyType      string `json:"userConfiguredPolicyType"`
	SandboxAutoRunSettingKnown    bool   `json:"sandboxAutoRunSettingKnown"`
	SandboxAutoRunSettingEnabled  bool   `json:"sandboxAutoRunSettingEnabled"`
	StateDBPath                   string `json:"stateDBPath"`
	LatestLogPath                 string `json:"latestLogPath"`
	LatestLogTime                 string `json:"latestLogTime"`
	RecentSandboxUnsupportedError bool   `json:"recentSandboxUnsupportedError"`
	Warning                       string `json:"warning"`
	Error                         string `json:"error"`
}

type cursorAgentExecLogSnapshot struct {
	ApprovalMode                  string
	UserConfiguredPolicyType      string
	LatestLogPath                 string
	LatestLogTime                 time.Time
	RecentSandboxUnsupportedError bool
}

// DetectAgentRunModeStatus reads Cursor's local settings evidence without
// modifying Cursor. On Windows, Run Everything maps to insecure_none in logs.
func DetectAgentRunModeStatus() AgentRunModeStatus {
	status := AgentRunModeStatus{OS: runtime.GOOS}
	explicitSettingKnown := false
	stateDBPath, err := resolveCursorStateDBPath()
	if err == nil {
		status.StateDBPath = stateDBPath
		// Current Cursor versions persist Run Mode in the dedicated sandbox key.
		// The older composerState.yoloEnableRunEverything field may remain stale
		// after the UI has already been changed, so it is only a compatibility fallback.
		if enabled, ok, readErr := readCursorSandboxAutoRunSetting(stateDBPath); readErr == nil && ok {
			explicitSettingKnown = true
			status.SandboxAutoRunSettingKnown = true
			status.SandboxAutoRunSettingEnabled = enabled
			status.Detected = true
			status.Source = cursorStateSandboxAutoRunKey
			if enabled {
				status.RunMode = "protected"
			} else {
				status.RunMode = "run_everything"
				status.RunEverything = true
			}
		} else if readErr != nil {
			status.Error = readErr.Error()
		} else if runEverything, ok, readErr := readCursorRunEverythingSetting(stateDBPath); readErr == nil && ok {
			explicitSettingKnown = true
			status.Detected = true
			status.Source = cursorStateRunEverythingKey
			status.RunEverything = runEverything
			if runEverything {
				status.RunMode = "run_everything"
			} else {
				status.RunMode = "protected"
			}
		} else if readErr != nil {
			status.Error = readErr.Error()
		}
	} else {
		status.Error = err.Error()
	}

	logSnapshot := readRecentCursorAgentExecLogs()
	if !explicitSettingKnown && (logSnapshot.ApprovalMode != "" || logSnapshot.UserConfiguredPolicyType != "") {
		status.Detected = true
		status.Source = appendStatusSource(status.Source, "agent_exec_log")
		status.ApprovalMode = logSnapshot.ApprovalMode
		status.UserConfiguredPolicyType = logSnapshot.UserConfiguredPolicyType
		status.LatestLogPath = logSnapshot.LatestLogPath
		if !logSnapshot.LatestLogTime.IsZero() {
			status.LatestLogTime = logSnapshot.LatestLogTime.Format(time.RFC3339)
		}
		if strings.EqualFold(logSnapshot.UserConfiguredPolicyType, "insecure_none") ||
			strings.EqualFold(logSnapshot.ApprovalMode, "unrestricted") {
			status.RunEverything = true
			status.RunMode = "run_everything"
		} else if strings.TrimSpace(logSnapshot.UserConfiguredPolicyType) != "" ||
			strings.TrimSpace(logSnapshot.ApprovalMode) != "" {
			status.RunEverything = false
			if status.RunMode == "" || status.RunMode == "run_everything" {
				status.RunMode = "protected"
			}
		}
	}
	status.RecentSandboxUnsupportedError = logSnapshot.RecentSandboxUnsupportedError

	if runtime.GOOS == "windows" && !status.RunEverything {
		status.NeedsRunEverything = true
		status.Warning = "Cursor Agent Run Mode 当前不是 Run Everything，Windows 下可能阻塞 MCP/终端执行。请到 Cursor Settings -> Agent -> Run Mode 选择 Run Everything。"
	}
	return status
}

func readCursorRunEverythingSetting(path string) (bool, bool, error) {
	db, err := sql.Open("sqlite", path+"?mode=ro")
	if err != nil {
		return false, false, err
	}
	defer db.Close()
	db.SetMaxOpenConns(1)
	db.SetMaxIdleConns(1)

	ctx := context.Background()
	if _, err := db.ExecContext(ctx, fmt.Sprintf("PRAGMA busy_timeout = %d", cursorStateSQLiteBusyTimeoutMS)); err != nil {
		return false, false, err
	}
	var raw []byte
	err = db.QueryRowContext(ctx, "SELECT value FROM ItemTable WHERE key = ?", cursorStateApplicationUserKey).Scan(&raw)
	if err == sql.ErrNoRows {
		return false, false, nil
	}
	if err != nil {
		return false, false, err
	}
	var payload struct {
		ComposerState struct {
			RunEverything *bool `json:"yoloEnableRunEverything"`
		} `json:"composerState"`
	}
	if err := json.Unmarshal(raw, &payload); err != nil {
		return false, false, fmt.Errorf("解析 Cursor Run Mode 状态失败: %w", err)
	}
	if payload.ComposerState.RunEverything == nil {
		return false, false, nil
	}
	return *payload.ComposerState.RunEverything, true, nil
}

func readCursorSandboxAutoRunSetting(path string) (bool, bool, error) {
	db, err := sql.Open("sqlite", path+"?mode=ro")
	if err != nil {
		return false, false, err
	}
	defer db.Close()
	db.SetMaxOpenConns(1)
	db.SetMaxIdleConns(1)

	ctx := context.Background()
	if _, err := db.ExecContext(ctx, fmt.Sprintf("PRAGMA busy_timeout = %d", cursorStateSQLiteBusyTimeoutMS)); err != nil {
		return false, false, err
	}
	var raw []byte
	err = db.QueryRowContext(ctx, "SELECT value FROM ItemTable WHERE key = ?", cursorStateSandboxAutoRunKey).Scan(&raw)
	if err == sql.ErrNoRows {
		return false, false, nil
	}
	if err != nil {
		return false, false, err
	}
	switch strings.ToLower(strings.TrimSpace(string(raw))) {
	case "true", "1":
		return true, true, nil
	case "false", "0":
		return false, true, nil
	default:
		var parsed bool
		if err := json.Unmarshal(raw, &parsed); err != nil {
			return false, true, fmt.Errorf("解析 Cursor Agent Run Mode 状态失败: %w", err)
		}
		return parsed, true, nil
	}
}

func appendStatusSource(existing string, next string) string {
	existing = strings.TrimSpace(existing)
	next = strings.TrimSpace(next)
	if existing == "" {
		return next
	}
	if next == "" || strings.Contains(existing, next) {
		return existing
	}
	return existing + "," + next
}
