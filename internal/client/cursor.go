package client

import (
	"errors"
	"fmt"
	goruntime "runtime"

	"cursor/internal/cursor"
)

// ApplyCursorSettings 用于处理与 ApplyCursorSettings 相关的逻辑。
func (s *ProxyService) ApplyCursorSettings() error {
	if s == nil || s.proxy == nil {
		return fmt.Errorf("proxy is not initialized")
	}
	s.caFileMu.Lock()
	caCertPath, err := cursor.EnsureCACertFile(s.caCertPEM, s.caFilePath)
	if err == nil {
		s.caFilePath = caCertPath
	}
	s.caFileMu.Unlock()
	if err != nil {
		return fmt.Errorf("ensure ca cert file: %w", err)
	}

	switch goruntime.GOOS {
	case "windows":
		if err := cursor.EnsureCACertInstalled(s.caCertPEM, caCertPath); err != nil {
			return fmt.Errorf("install ca cert: %w", err)
		}
	case "darwin":
		if err := cursor.EnsureCACertInstalled(s.caCertPEM, caCertPath); err != nil {
			return fmt.Errorf("install ca cert: %w", err)
		}
		if err := cursor.SetSystemNodeExtraCACerts(caCertPath); err != nil {
			return fmt.Errorf("set node extra ca certs: %w", err)
		}
	}

	if err := cursor.WriteUserProxySettings(cursor.ProxyURLFromListenAddr(s.proxy.Snapshot().ListenAddr)); err != nil {
		rollbackErr := s.ClearCursorSettings()
		return errors.Join(err, rollbackErr)
	}
	s.setCursorSettingsApplied(true)
	return nil
}

// ClearCursorSettings 用于处理与 ClearCursorSettings 相关的逻辑。
func (s *ProxyService) ClearCursorSettings() error {
	var clearErr error
	if err := cursor.ClearUserProxySettings(); err != nil {
		clearErr = errors.Join(clearErr, err)
	} else {
		s.setCursorSettingsApplied(false)
	}
	if goruntime.GOOS == "darwin" {
		if err := cursor.ClearSystemNodeExtraCACerts(); err != nil {
			clearErr = errors.Join(clearErr, err)
		}
	}
	return clearErr
}

// ClearRuntimeModelAdapters removes the remote model configuration while the
// service is stopped. StartProxy repopulates it during the next license sync.
func (s *ProxyService) ClearRuntimeModelAdapters() error {
	if s == nil {
		return nil
	}
	cfg, err := s.LoadUserConfig()
	if err != nil {
		return err
	}
	if len(cfg.ModelAdapters) == 0 {
		return nil
	}
	cfg.ModelAdapters = nil
	if err := s.SaveUserConfig(cfg); err != nil {
		return fmt.Errorf("clear runtime model adapters: %w", err)
	}
	return nil
}

// GetDeviceID 用于处理与 GetDeviceID 相关的逻辑。
func (s *ProxyService) GetDeviceID() (string, error) {
	return cursor.GetDeviceID()
}
