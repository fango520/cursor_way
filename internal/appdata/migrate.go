package appdata

import (
	"fmt"
	"io"
	"os"
	"path/filepath"
)

func ensureAssistantHome() error {
	migrateLegacyAssistantHome()
	if err := ensurePrivateDir(RootDir()); err != nil {
		return fmt.Errorf("create assistant home: %w", err)
	}
	if err := ensurePrivateDir(DataRootPath()); err != nil {
		return fmt.Errorf("create data root: %w", err)
	}
	if err := ensurePrivateDir(HistoryRootPath()); err != nil {
		return fmt.Errorf("create history root: %w", err)
	}
	if err := ensurePrivateDir(RulesRootPath()); err != nil {
		return fmt.Errorf("create rules root: %w", err)
	}
	if err := ensurePrivateDir(LogsRootPath()); err != nil {
		return fmt.Errorf("create logs root: %w", err)
	}
	return nil
}

// migrateLegacyAssistantHome keeps upgrades from older Windows and macOS
// builds recoverable. It only copies files that are absent in the new root;
// the old root is intentionally retained so a failed upgrade is reversible.
func migrateLegacyAssistantHome() {
	for _, legacyRoot := range legacyRootDirs() {
		copyLegacyFile(filepath.Join(legacyRoot, "config.yaml"), filepath.Join(RootDir(), "config.yaml"))
		copyLegacyTree(filepath.Join(legacyRoot, "rules"), RulesRootPath())
	}
}

func copyLegacyTree(sourceRoot string, targetRoot string) {
	_ = filepath.Walk(sourceRoot, func(path string, info os.FileInfo, err error) error {
		if err != nil || info == nil {
			return nil
		}
		rel, err := filepath.Rel(sourceRoot, path)
		if err != nil {
			return nil
		}
		targetPath := filepath.Join(targetRoot, rel)
		if info.IsDir() {
			_ = os.MkdirAll(targetPath, 0o700)
			return nil
		}
		if info.Mode().IsRegular() {
			copyLegacyFile(path, targetPath)
		}
		return nil
	})
}

func copyLegacyFile(sourcePath string, targetPath string) {
	if _, err := os.Stat(targetPath); err == nil {
		return
	}
	sourceFile, err := os.Open(sourcePath)
	if err != nil {
		return
	}
	defer sourceFile.Close()
	info, err := sourceFile.Stat()
	if err != nil || !info.Mode().IsRegular() {
		return
	}
	if err := os.MkdirAll(filepath.Dir(targetPath), 0o700); err != nil {
		return
	}
	targetFile, err := os.OpenFile(targetPath, os.O_CREATE|os.O_WRONLY|os.O_EXCL, 0o600)
	if err != nil {
		return
	}
	defer targetFile.Close()
	_, _ = io.Copy(targetFile, sourceFile)
}

func ensurePrivateDir(path string) error {
	if err := os.MkdirAll(path, 0o700); err != nil {
		return err
	}
	// MkdirAll does not tighten permissions on directories that already exist.
	// These paths contain credentials, usage data, and local history.
	return os.Chmod(path, 0o700)
}

func EnsureAssistantHome() error {
	return ensureAssistantHome()
}
