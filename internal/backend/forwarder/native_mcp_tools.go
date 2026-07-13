package forwarder

import (
	"context"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"time"

	runtimecore "cursor/internal/backend/agent/core"
)

func (service *Service) handleNativeCursorAppControlToolInvocation(stream *ActiveStream, invocation runtimecore.ToolInvocation) (bool, error) {
	payload, err := runtimecore.DecodeMCPToolPayload(invocation.ArgsJSON)
	if err != nil {
		return false, nil
	}
	serverIdentifier := firstNonEmpty(strings.TrimSpace(payload.Server), strings.TrimSpace(payload.ProviderIdentifier))
	toolName := strings.TrimSpace(payload.ToolName)
	if toolName == "" {
		toolName = runtimecore.InferMCPToolName(serverIdentifier, payload.Name)
	}
	if serverIdentifier == "" && strings.TrimSpace(payload.Name) != "" {
		serverIdentifier = runtimecore.InferMCPServerIdentifier(payload.Name)
	}
	if strings.TrimSpace(serverIdentifier) != "cursor-app-control" {
		return false, nil
	}
	switch strings.TrimSpace(toolName) {
	case "create_project":
		return true, service.completeNativeCreateProject(stream, invocation, payload)
	case "move_agent_to_root":
		return true, service.completeNativeMoveAgentToRoot(stream, invocation, payload)
	default:
		return false, nil
	}
}

func (service *Service) completeNativeCreateProject(stream *ActiveStream, invocation runtimecore.ToolInvocation, payload runtimecore.MCPToolPayload) error {
	projectPath := nativeMCPPathArg(payload)
	if projectPath == "" {
		return service.completeNativeMCPResult(stream, invocation, "cursor-app-control create_project failed: path is required")
	}
	cleanPath := filepath.Clean(projectPath)
	if err := os.MkdirAll(cleanPath, 0755); err != nil {
		return service.completeNativeMCPResult(stream, invocation, fmt.Sprintf("cursor-app-control create_project failed: %v", err))
	}
	gitSummary := nativeGitInitSummary(cleanPath)
	stream.mu.Lock()
	stream.WorkspacePaths = []string{cleanPath}
	stream.UpdatedAt = time.Now().UTC()
	stream.mu.Unlock()
	return service.completeNativeMCPResult(stream, invocation, fmt.Sprintf("cursor-app-control create_project success path=%s%s", cleanPath, gitSummary))
}

func (service *Service) completeNativeMoveAgentToRoot(stream *ActiveStream, invocation runtimecore.ToolInvocation, payload runtimecore.MCPToolPayload) error {
	rootPath := nativeMCPPathArg(payload)
	if rootPath == "" {
		return service.completeNativeMCPResult(stream, invocation, "cursor-app-control move_agent_to_root failed: path is required")
	}
	cleanPath := filepath.Clean(rootPath)
	info, err := os.Stat(cleanPath)
	if err != nil {
		return service.completeNativeMCPResult(stream, invocation, fmt.Sprintf("cursor-app-control move_agent_to_root failed: %v", err))
	}
	if !info.IsDir() {
		return service.completeNativeMCPResult(stream, invocation, fmt.Sprintf("cursor-app-control move_agent_to_root failed: not a directory: %s", cleanPath))
	}
	stream.mu.Lock()
	stream.WorkspacePaths = []string{cleanPath}
	stream.UpdatedAt = time.Now().UTC()
	stream.mu.Unlock()
	return service.completeNativeMCPResult(stream, invocation, fmt.Sprintf("cursor-app-control move_agent_to_root success path=%s", cleanPath))
}

func (service *Service) completeNativeMCPResult(stream *ActiveStream, invocation runtimecore.ToolInvocation, resultText string) error {
	if err := service.appendToolResult(stream, invocation.CallID, invocation.ToolName, invocation.ArgsJSON, resultText, invocation.ReasoningContent, nil); err != nil {
		return err
	}
	if err := service.publishToolCallCompleted(stream.RequestID, invocation.CallID, invocation.ModelCallID, nil); err != nil {
		return err
	}
	if err := service.syncSummaryCarryForward(stream.ConversationID, stream.RequestID, invocation.ModelCallID); err != nil {
		return err
	}
	if err := service.publishCheckpoint(stream.RequestID, stream.ConversationID); err != nil {
		return err
	}
	return service.reconcileStream(stream)
}

func nativeMCPPathArg(payload runtimecore.MCPToolPayload) string {
	for _, key := range []string{"path", "root", "rootPath", "projectPath", "folder", "folderPath"} {
		if value := strings.TrimSpace(readStringAny(payload.Arguments[key])); value != "" {
			return value
		}
	}
	return ""
}

func nativeGitInitSummary(projectPath string) string {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	command := exec.CommandContext(ctx, "git", "-C", projectPath, "init")
	output, err := command.CombinedOutput()
	trimmedOutput := strings.TrimSpace(string(output))
	if err != nil {
		if trimmedOutput == "" {
			trimmedOutput = err.Error()
		}
		return fmt.Sprintf(" git_init=failed(%s)", trimmedOutput)
	}
	if trimmedOutput == "" {
		return " git_init=ok"
	}
	encoded, _ := json.Marshal(trimmedOutput)
	return fmt.Sprintf(" git_init=%s", string(encoded))
}
