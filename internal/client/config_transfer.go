package client

import (
	"bytes"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strings"

	serverconfig "cursor/internal/backend/server/config"
	"gopkg.in/yaml.v3"
)

const maxConfigTransferFileSize = 4 << 20

// ExportUserConfig writes the complete configuration as a restrictive YAML file.
func (s *ProxyService) ExportUserConfig(path string) (string, error) {
	if s == nil {
		return "", errors.New("配置服务未初始化")
	}
	target := normalizeConfigExportPath(path)
	if target == "" {
		return "", errors.New("导出路径不能为空")
	}
	s.configMu.Lock()
	defer s.configMu.Unlock()
	cfg, err := s.loadUserConfig()
	if err != nil {
		return "", fmt.Errorf("读取当前配置失败: %w", err)
	}
	data, err := yaml.Marshal(cfg)
	if err != nil {
		return "", fmt.Errorf("序列化导出配置失败: %w", err)
	}
	if err := writeExportedUserConfig(target, data); err != nil {
		return "", err
	}
	return target, nil
}

// ImportUserConfig validates and replaces the complete configuration while stopped.
func (s *ProxyService) ImportUserConfig(path string) (UserConfig, error) {
	if s == nil {
		return serverconfig.Config{}, errors.New("配置服务未初始化")
	}
	s.lifecycleMu.Lock()
	defer s.lifecycleMu.Unlock()
	s.configMu.Lock()
	defer s.configMu.Unlock()
	if err := ensureConfigImportAllowed(s.GetState()); err != nil {
		return serverconfig.Config{}, err
	}
	data, err := readImportedUserConfig(path)
	if err != nil {
		return serverconfig.Config{}, err
	}
	cfg, err := decodeImportedUserConfig(data)
	if err != nil {
		return serverconfig.Config{}, err
	}
	if err := s.saveUserConfig(cfg); err != nil {
		return serverconfig.Config{}, fmt.Errorf("保存导入配置失败: %w", err)
	}
	persisted, err := s.loadUserConfig()
	if err != nil {
		return serverconfig.Config{}, fmt.Errorf("重新读取导入配置失败: %w", err)
	}
	s.emitUserConfigChanged(persisted)
	return persisted, nil
}

func normalizeConfigExportPath(path string) string {
	p := strings.TrimSpace(path)
	if p == "" {
		return ""
	}
	ext := strings.ToLower(filepath.Ext(p))
	if ext != ".yaml" && ext != ".yml" {
		p += ".yaml"
	}
	return filepath.Clean(p)
}
func writeExportedUserConfig(path string, data []byte) error {
	f, err := os.CreateTemp(filepath.Dir(path), ".cursor-byok-config-*.tmp")
	if err != nil {
		return fmt.Errorf("创建导出配置临时文件失败: %w", err)
	}
	tmp := f.Name()
	defer os.Remove(tmp)
	if err := f.Chmod(0o600); err != nil {
		_ = f.Close()
		return err
	}
	if _, err := f.Write(data); err != nil {
		_ = f.Close()
		return err
	}
	if err := f.Sync(); err != nil {
		_ = f.Close()
		return err
	}
	if err := f.Close(); err != nil {
		return err
	}
	if err := replaceExportFile(tmp, path); err != nil {
		return fmt.Errorf("替换导出配置失败: %w", err)
	}
	return nil
}
func ensureConfigImportAllowed(state ProxyState) error {
	if state.BackendRunning || state.ProxyRunning || state.Running {
		return errors.New("服务运行中不能导入完整配置，请先停止服务")
	}
	return nil
}
func readImportedUserConfig(path string) ([]byte, error) {
	p := strings.TrimSpace(path)
	if p == "" {
		return nil, errors.New("导入路径不能为空")
	}
	f, err := os.Open(p)
	if err != nil {
		return nil, fmt.Errorf("打开导入配置失败: %w", err)
	}
	defer f.Close()
	info, err := f.Stat()
	if err != nil {
		return nil, err
	}
	if !info.Mode().IsRegular() {
		return nil, errors.New("导入配置必须是普通文件")
	}
	if info.Size() > maxConfigTransferFileSize {
		return nil, fmt.Errorf("导入配置不能超过 %d MiB", maxConfigTransferFileSize>>20)
	}
	data, err := io.ReadAll(io.LimitReader(f, maxConfigTransferFileSize+1))
	if err != nil {
		return nil, err
	}
	if len(data) > maxConfigTransferFileSize {
		return nil, fmt.Errorf("导入配置不能超过 %d MiB", maxConfigTransferFileSize>>20)
	}
	return data, nil
}
func decodeImportedUserConfig(data []byte) (serverconfig.Config, error) {
	dec := yaml.NewDecoder(bytes.NewReader(data))
	dec.KnownFields(true)
	var cfg serverconfig.Config
	if err := dec.Decode(&cfg); err != nil {
		return serverconfig.Config{}, fmt.Errorf("导入配置包含未知字段或无效 YAML: %w", err)
	}
	var trailing any
	if err := dec.Decode(&trailing); err == nil {
		return serverconfig.Config{}, errors.New("导入配置只能包含单个 YAML 文档")
	} else if !errors.Is(err, io.EOF) {
		return serverconfig.Config{}, err
	}
	normalized, err := serverconfig.NormalizeConfig(cfg)
	if err != nil {
		return serverconfig.Config{}, fmt.Errorf("导入配置校验失败: %w", err)
	}
	return normalized, nil
}
