//go:build windows

package cursor

import (
	"crypto/sha1"
	"crypto/x509"
	"encoding/pem"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"syscall"
	"time"
	"unsafe"

	"cursor/internal/logger"
	"golang.org/x/sys/windows"
)

const (
	windowsRootStoreName  = "Root"
	windowsCertutilExe    = "certutil.exe"
	windowsUserCancelCode = 1223

	shellExecuteMaskNoCloseProcess = 0x00000040
	certutilTimeoutMillis          = 30 * 1000
)

var shellExecuteExW = windows.NewLazySystemDLL("shell32.dll").NewProc("ShellExecuteExW")

// shellExecuteInfo is SHELLEXECUTEINFOW. We use ShellExecuteExW rather than
// ShellExecuteW so the launched elevated process can be awaited and checked.
type shellExecuteInfo struct {
	CbSize        uint32
	FMask         uint32
	Hwnd          windows.Handle
	Verb          *uint16
	File          *uint16
	Parameters    *uint16
	Directory     *uint16
	Show          int32
	InstApp       windows.Handle
	IDList        unsafe.Pointer
	Class         *uint16
	KeyClass      windows.Handle
	HotKey        uint32
	IconOrMonitor windows.Handle
	Process       windows.Handle
}

// getCertThumbprint 获取证书的SHA1指纹，用于唯一标识证书
func getCertThumbprint(certPEM []byte) (string, error) {
	block, _ := pem.Decode(certPEM)
	if block == nil {
		return "", fmt.Errorf("无法解析证书 PEM")
	}
	cert, err := x509.ParseCertificate(block.Bytes)
	if err != nil {
		return "", fmt.Errorf("解析证书失败: %w", err)
	}
	// SHA1 指纹，certutil 使用此格式
	thumbprint := fmt.Sprintf("%X", sha1.Sum(cert.Raw))
	return thumbprint, nil
}

// hideWindow 返回隐藏命令行窗口的 SysProcAttr
func hideWindow() *syscall.SysProcAttr {
	return &syscall.SysProcAttr{
		HideWindow: true,
	}
}

// resolveWindowsExecutable resolves system tools without relying solely on the
// PATH inherited by a GUI-launched process. Windows desktop apps can start with
// a stale or incomplete PATH even though the tools are present on disk.
func resolveWindowsExecutable(name string) (string, error) {
	roots := []string{os.Getenv("SystemRoot"), os.Getenv("windir")}
	candidates := make([]string, 0, len(roots)*2+2)
	for _, root := range roots {
		root = strings.TrimSpace(root)
		if root == "" {
			continue
		}
		candidates = append(candidates,
			filepath.Join(root, "System32", name),
			filepath.Join(root, "Sysnative", name),
		)
	}

	for _, candidate := range candidates {
		if info, err := os.Stat(candidate); err == nil && !info.IsDir() {
			return candidate, nil
		}
	}
	if resolved, err := exec.LookPath(name); err == nil {
		return resolved, nil
	}

	return "", fmt.Errorf("未找到 %s：请确认 Windows 系统组件已安装，或将其目录加入 PATH", name)
}

// isCACertInstalled 检查 CA 证书是否已安装到 Windows 系统根证书存储。
// 默认不带 -user，表示 LocalMachine\Root。
func isCACertInstalled(certPEM []byte, currentUser bool) (bool, error) {
	thumbprint, err := getCertThumbprint(certPEM)
	if err != nil {
		return false, fmt.Errorf("获取证书指纹失败: %w", err)
	}

	certutilPath, err := resolveWindowsExecutable(windowsCertutilExe)
	if err != nil {
		return false, fmt.Errorf("定位 certutil.exe 失败: %w", err)
	}
	args := []string{"-verifystore", windowsRootStoreName, thumbprint}
	if currentUser {
		args = append([]string{"-user"}, args...)
	}
	cmd := exec.Command(certutilPath, args...)
	cmd.SysProcAttr = hideWindow()
	output, err := cmd.CombinedOutput()
	if err != nil {
		var exitErr *exec.ExitError
		if errors.As(err, &exitErr) {
			// certutil 在找不到证书时返回非零退出码。
			logger.Infof("isCACertInstalled: cert not found in %s store, thumbprint=%s exitCode=%d", certStoreLabel(currentUser), thumbprint, exitErr.ExitCode())
			return false, nil
		}
		return false, fmt.Errorf("执行 certutil 检查%s证书存储失败：%s", certStoreLabel(currentUser), friendlyCertutilFailure(err, output))
	}

	outStr := strings.ToUpper(string(output))
	if strings.Contains(outStr, thumbprint) {
		logger.Infof("isCACertInstalled: cert found in %s store, thumbprint=%s", certStoreLabel(currentUser), thumbprint)
		return true, nil
	}

	// 某些 Windows 语言环境下 certutil 的文本不同，这里仍然按未找到处理。
	logger.Infof("isCACertInstalled: cert not found in %s store, thumbprint=%s", certStoreLabel(currentUser), thumbprint)
	return false, nil
}

func certStoreLabel(currentUser bool) string {
	if currentUser {
		return "当前用户"
	}
	return "系统"
}

func quoteWindowsCommandArg(value string) string {
	if value == "" {
		return "\"\""
	}
	if !strings.ContainsAny(value, " \t\"") {
		return value
	}

	var builder strings.Builder
	builder.Grow(len(value) + 2)
	builder.WriteByte('"')
	backslashes := 0
	for _, char := range value {
		switch char {
		case '\\':
			backslashes++
		case '"':
			builder.WriteString(strings.Repeat("\\", backslashes*2+1))
			builder.WriteRune(char)
			backslashes = 0
		default:
			builder.WriteString(strings.Repeat("\\", backslashes))
			builder.WriteRune(char)
			backslashes = 0
		}
	}
	builder.WriteString(strings.Repeat("\\", backslashes*2))
	builder.WriteByte('"')
	return builder.String()
}

// runElevatedCertutil uses ShellExecuteExW's runas verb directly. This avoids
// spawning PowerShell, which is commonly blocked by AppLocker/WDAC policies.
func runElevatedCertutil(args ...string) error {
	certutilPath, err := resolveWindowsExecutable(windowsCertutilExe)
	if err != nil {
		return fmt.Errorf("定位 certutil.exe 失败: %w", err)
	}
	verb, err := windows.UTF16PtrFromString("runas")
	if err != nil {
		return fmt.Errorf("准备 UAC 提权动作失败: %w", err)
	}
	file, err := windows.UTF16PtrFromString(certutilPath)
	if err != nil {
		return fmt.Errorf("准备 certutil 路径失败: %w", err)
	}
	quotedArgs := make([]string, 0, len(args))
	for _, arg := range args {
		quotedArgs = append(quotedArgs, quoteWindowsCommandArg(arg))
	}
	argumentString, err := windows.UTF16PtrFromString(strings.Join(quotedArgs, " "))
	if err != nil {
		return fmt.Errorf("准备 certutil 参数失败: %w", err)
	}
	info := shellExecuteInfo{
		CbSize:     uint32(unsafe.Sizeof(shellExecuteInfo{})),
		FMask:      shellExecuteMaskNoCloseProcess,
		Verb:       verb,
		File:       file,
		Parameters: argumentString,
		Show:       windows.SW_HIDE,
	}
	result, _, callErr := shellExecuteExW.Call(uintptr(unsafe.Pointer(&info)))
	if result == 0 {
		return friendlyShellExecuteFailure(callErr)
	}
	if info.Process == 0 {
		return fmt.Errorf("Windows 已启动 certutil，但未返回进程句柄；无法确认管理员导入结果")
	}
	defer windows.CloseHandle(info.Process)

	status, err := windows.WaitForSingleObject(info.Process, certutilTimeoutMillis)
	if err != nil {
		return fmt.Errorf("等待管理员权限的 certutil 完成失败：%w", err)
	}
	if status == uint32(windows.WAIT_TIMEOUT) {
		return fmt.Errorf("管理员权限的 certutil 在 30 秒内未完成；请确认没有被安全软件或策略阻塞")
	}
	if status != windows.WAIT_OBJECT_0 {
		return fmt.Errorf("等待管理员权限的 certutil 时返回异常状态：%d", status)
	}

	var exitCode uint32
	if err := windows.GetExitCodeProcess(info.Process, &exitCode); err != nil {
		return fmt.Errorf("读取 certutil 退出状态失败：%w", err)
	}
	if exitCode != 0 {
		return fmt.Errorf("管理员权限的 certutil 导入失败（退出码 %d）；若设备受企业策略管理，请让管理员允许 certutil.exe", exitCode)
	}
	return nil
}

func friendlyShellExecuteFailure(err error) error {
	if errors.Is(err, windows.ERROR_CANCELLED) || errors.Is(err, syscall.Errno(windowsUserCancelCode)) {
		return fmt.Errorf("用户取消了管理员权限授予；请在 UAC 提示中选择“是”")
	}
	if errors.Is(err, windows.ERROR_ACCESS_DISABLED_BY_POLICY) || errors.Is(err, windows.ERROR_ACCESS_DENIED) || strings.Contains(strings.ToLower(err.Error()), "policy") {
		return fmt.Errorf("Windows 安全策略阻止了 certutil.exe；请联系管理员放行该系统组件，或允许当前用户证书存储")
	}
	return fmt.Errorf("Windows UAC 提权启动 certutil 失败：%w", err)
}

func installCACertToCurrentUserStore(certPEM []byte, certPath string) error {
	certutilPath, err := resolveWindowsExecutable(windowsCertutilExe)
	if err != nil {
		return fmt.Errorf("定位 certutil.exe 失败: %w", err)
	}
	cmd := exec.Command(certutilPath, "-user", "-addstore", windowsRootStoreName, certPath)
	cmd.SysProcAttr = hideWindow()
	output, err := cmd.CombinedOutput()
	if err != nil {
		return fmt.Errorf("导入 CA 到当前用户证书存储失败：%s", friendlyCertutilFailure(err, output))
	}
	installed, verifyErr := isCACertInstalled(certPEM, true)
	if verifyErr != nil {
		return fmt.Errorf("验证当前用户证书存储失败：%w", verifyErr)
	}
	if !installed {
		return fmt.Errorf("certutil 已执行，但当前用户证书存储中未找到 CA")
	}
	return nil
}

func friendlyCertutilFailure(err error, output []byte) string {
	detail := strings.TrimSpace(string(output))
	if detail == "" {
		detail = err.Error()
	}
	lower := strings.ToLower(detail)
	if strings.Contains(lower, "access is denied") || strings.Contains(lower, "access denied") {
		return "当前用户证书存储拒绝写入，请使用管理员权限导入"
	}
	if strings.Contains(lower, "restricted by your administrator") || strings.Contains(lower, "policy rule") {
		return "Windows 安全策略阻止了 certutil.exe"
	}
	return detail
}

// installCACertToWindowsStore 将 CA 证书安装到 Windows 系统根证书存储。
// LocalMachine\Root 需要管理员权限，因此这里会触发 UAC 提权。
func installCACertToWindowsStore(certPEM []byte, certPath string) error {
	thumbprint, err := getCertThumbprint(certPEM)
	if err != nil {
		return fmt.Errorf("获取证书指纹失败: %w", err)
	}

	logger.Infof("installCACertToWindowsStore: installing cert into system store, path=%s thumbprint=%s", certPath, thumbprint)

	if err := runElevatedCertutil("-addstore", windowsRootStoreName, certPath); err != nil {
		return err
	}

	deadline := time.Now().Add(10 * time.Second)
	for time.Now().Before(deadline) {
		installed, verifyErr := isCACertInstalled(certPEM, false)
		if verifyErr == nil && installed {
			logger.Infof("installCACertToWindowsStore: cert installed successfully into system store, thumbprint=%s", thumbprint)
			return nil
		}
		time.Sleep(250 * time.Millisecond)
	}
	return fmt.Errorf("管理员导入命令已启动，但系统证书存储中仍未找到 CA；请确认 UAC 已批准且安全策略允许 certutil.exe")
}

// EnsureCACertInstalled 确保证书已安装到 Windows 系统信任存储。
func EnsureCACertInstalled(certPEM []byte, certPath string) error {
	userInstalled, currentUserErr := isCACertInstalled(certPEM, true)
	if currentUserErr == nil && userInstalled {
		logger.Infof("ensureCACertInstalled: cert already installed in current-user store, skipping system install")
		return nil
	}
	if currentUserErr == nil {
		currentUserErr = installCACertToCurrentUserStore(certPEM, certPath)
		if currentUserErr == nil {
			logger.Infof("ensureCACertInstalled: installed cert into current-user store without elevation")
			return nil
		}
	}
	logger.Infof("ensureCACertInstalled: current-user install unavailable, falling back to elevated system install: %v", currentUserErr)

	systemInstalled, systemCheckErr := isCACertInstalled(certPEM, false)
	if systemCheckErr == nil && systemInstalled {
		logger.Infof("ensureCACertInstalled: cert already installed in system store, skipping elevated install")
		return nil
	}
	if systemErr := installCACertToWindowsStore(certPEM, certPath); systemErr != nil {
		if systemCheckErr != nil {
			return fmt.Errorf("无法导入 CA 证书。当前用户证书存储：%v；系统证书存储检查：%v；系统证书存储导入：%w", currentUserErr, systemCheckErr, systemErr)
		}
		return fmt.Errorf("无法导入 CA 证书。当前用户证书存储：%v；系统证书存储：%w", currentUserErr, systemErr)
	}
	return nil
}
