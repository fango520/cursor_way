package historymetrics

import (
	"bytes"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"time"
)

const usageRecentEventLimit = 500

// SeedUsageRecords 用授权服务器返回的完整快照重建当前卡密的本地 usage 缓存。
// 空快照也会清空本地文件，避免旧的本地统计残留。
func SeedUsageRecords(path string, records []UsageRecord) error {
	return SeedUsageSnapshot(path, records, UsageSyncState{})
}

// SeedUsageSnapshot 用授权服务器快照重建缓存，并在全部记录写入成功后保存同步水位。
func SeedUsageSnapshot(path string, records []UsageRecord, syncState UsageSyncState) error {
	trimmed := strings.TrimSpace(path)
	if trimmed == "" {
		return nil
	}

	eventByID := make(map[string]usageFileEvent, len(records))
	for _, record := range records {
		event, ok := usageEventFromRecord(record)
		if !ok || normalizeUsageOperation(event.Op) == "delete" {
			continue
		}
		oldEvent, exists := eventByID[event.EventID]
		if !exists || usageEventIsNewer(event, oldEvent) {
			eventByID[event.EventID] = event
		}
	}
	events := make([]usageFileEvent, 0, len(eventByID))
	for _, event := range eventByID {
		events = append(events, event)
	}
	sort.SliceStable(events, func(i, j int) bool {
		left := events[i]
		right := events[j]
		if left.At.Equal(right.At) {
			return strings.TrimSpace(left.EventID) > strings.TrimSpace(right.EventID)
		}
		return left.At.After(right.At)
	})

	doc := usageFileDocument{
		SchemaVersion: usageFileSchemaVersion,
		Source:        "authorization_server",
		UpdatedAt:     time.Now().UTC(),
		RemoteSync:    normalizedUsageSyncState(syncState),
		Totals:        usageFileTotals{},
		Daily:         make([]usageFileDaily, 0),
		RecentEvents:  make([]usageFileEvent, 0, minInt(len(events), usageRecentEventLimit)),
		EventIndex:    make(map[string]usageFileEvent),
	}
	for _, event := range events {
		applyUsageFileDelta(&doc, event.At, usageFileEventDelta(event))
	}
	doc.RecentEvents = trimRecentUsageEvents(events, usageRecentEventLimit)
	doc.EventIndex = buildUsageEventIndex(events)
	return writeUsageDocument(trimmed, doc)
}

func usageEventFromRecord(record UsageRecord) (usageFileEvent, bool) {
	createdAt, ok := parseUsageTime(record.CreatedAt)
	if !ok {
		createdAt = time.Now().UTC()
	}
	requestID := strings.TrimSpace(record.RequestID)
	modelCallID := strings.TrimSpace(record.ModelCallID)
	conversationID := strings.TrimSpace(record.ConversationID)
	eventID := strings.TrimSpace(record.EventID)
	if eventID == "" && requestID == "" && modelCallID == "" && conversationID == "" {
		return usageFileEvent{}, false
	}
	if eventID == "" {
		eventID = requestID
		if eventID == "" {
			eventID = modelCallID
		}
		if eventID == "" {
			eventID = conversationID
		}
		if modelCallID != "" && !strings.Contains(eventID, modelCallID) {
			eventID += "::" + modelCallID
		}
		if conversationID != "" && !strings.Contains(eventID, conversationID) {
			eventID += "::" + conversationID
		}
		eventID += "::" + createdAt.UTC().Format(time.RFC3339Nano)
	}
	updatedAt, updatedAtOK := parseUsageTime(record.UpdatedAt)
	if !updatedAtOK {
		updatedAt = createdAt
	}
	totalTokens := record.TotalTokens
	if totalTokens <= 0 {
		totalTokens = record.InputTokens + record.OutputTokens + record.CacheReadTokens + record.CacheWriteTokens
	}
	return usageFileEvent{
		EventID:          eventID,
		ChangeSeq:        record.ChangeSeq,
		RecordVersion:    record.RecordVersion,
		Op:               normalizeUsageOperation(record.Op),
		Kind:             normalizeUsageEventKind(record.Kind),
		Status:           strings.TrimSpace(record.Status),
		At:               createdAt.UTC(),
		UpdatedAt:        updatedAt.UTC(),
		Provider:         strings.TrimSpace(record.Provider),
		RuntimeModelID:   strings.TrimSpace(record.RuntimeModelID),
		RequestID:        requestID,
		ModelCallID:      modelCallID,
		ConversationID:   conversationID,
		InputTokens:      record.InputTokens,
		OutputTokens:     record.OutputTokens,
		CacheReadTokens:  record.CacheReadTokens,
		CacheWriteTokens: record.CacheWriteTokens,
		TotalTokens:      totalTokens,
		TotalCost:        nonNegativeFloat64(record.TotalCost),
		UsagePresent:     record.UsagePresent,
	}, true
}

func writeUsageDocument(path string, payload usageFileDocument) error {
	if err := os.MkdirAll(filepath.Dir(path), 0o700); err != nil {
		return fmt.Errorf("create usage directory: %w", err)
	}
	data, err := json.Marshal(payload)
	if err != nil {
		return fmt.Errorf("marshal usage document: %w", err)
	}
	var pretty bytes.Buffer
	if err := json.Indent(&pretty, data, "", "  "); err == nil {
		data = pretty.Bytes()
	}
	tempFile, err := os.CreateTemp(filepath.Dir(path), filepath.Base(path)+".tmp-*")
	if err != nil {
		return fmt.Errorf("create temp usage file: %w", err)
	}
	tempPath := tempFile.Name()
	defer func() {
		_ = tempFile.Close()
		_ = os.Remove(tempPath)
	}()
	if _, err := tempFile.Write(append(data, '\n')); err != nil {
		return fmt.Errorf("write temp usage file: %w", err)
	}
	if err := tempFile.Close(); err != nil {
		return fmt.Errorf("close temp usage file: %w", err)
	}
	if err := os.Rename(tempPath, path); err != nil {
		return fmt.Errorf("replace usage file: %w", err)
	}
	return nil
}

func minInt(left, right int) int {
	if left < right {
		return left
	}
	return right
}

func trimRecentUsageEvents(items []usageFileEvent, limit int) []usageFileEvent {
	if limit <= 0 || len(items) <= limit {
		return items
	}
	return items[:limit]
}

func buildUsageEventIndex(items []usageFileEvent) map[string]usageFileEvent {
	index := make(map[string]usageFileEvent, len(items))
	for _, event := range items {
		event.EventID = strings.TrimSpace(event.EventID)
		if event.EventID == "" {
			continue
		}
		event.Kind = normalizeUsageEventKind(event.Kind)
		index[event.EventID] = event
	}
	return index
}

type usageFileDelta struct {
	providerCalls     int64
	turnsTotal        int64
	validTurnsTotal   int64
	invalidTurnsTotal int64
	inputTokens       int64
	outputTokens      int64
	cacheReadTokens   int64
	cacheWriteTokens  int64
	totalTokens       int64
	totalCost         float64
}

func usageFileEventDelta(event usageFileEvent) usageFileDelta {
	switch normalizeUsageEventKind(event.Kind) {
	case "turn_finalized":
		delta := usageFileDelta{turnsTotal: 1}
		if strings.TrimSpace(event.Status) == "completed" {
			delta.validTurnsTotal = 1
		} else {
			delta.invalidTurnsTotal = 1
		}
		return delta
	default:
		return usageFileDelta{
			providerCalls:    1,
			inputTokens:      nonNegativeInt64(event.InputTokens),
			outputTokens:     nonNegativeInt64(event.OutputTokens),
			cacheReadTokens:  nonNegativeInt64(event.CacheReadTokens),
			cacheWriteTokens: nonNegativeInt64(event.CacheWriteTokens),
			totalTokens:      nonNegativeInt64(event.TotalTokens),
			totalCost:        nonNegativeFloat64(event.TotalCost),
		}
	}
}

func negateUsageFileDelta(value usageFileDelta) usageFileDelta {
	return usageFileDelta{
		providerCalls:     -value.providerCalls,
		turnsTotal:        -value.turnsTotal,
		validTurnsTotal:   -value.validTurnsTotal,
		invalidTurnsTotal: -value.invalidTurnsTotal,
		inputTokens:       -value.inputTokens,
		outputTokens:      -value.outputTokens,
		cacheReadTokens:   -value.cacheReadTokens,
		cacheWriteTokens:  -value.cacheWriteTokens,
		totalTokens:       -value.totalTokens,
		totalCost:         -value.totalCost,
	}
}

func applyUsageFileDelta(doc *usageFileDocument, at time.Time, delta usageFileDelta) {
	if doc == nil {
		return
	}
	doc.Totals.ProviderCalls = clampNonNegativeInt64(doc.Totals.ProviderCalls + delta.providerCalls)
	doc.Totals.TurnsTotal = clampNonNegativeInt64(doc.Totals.TurnsTotal + delta.turnsTotal)
	doc.Totals.ValidTurnsTotal = clampNonNegativeInt64(doc.Totals.ValidTurnsTotal + delta.validTurnsTotal)
	doc.Totals.InvalidTurnsTotal = clampNonNegativeInt64(doc.Totals.InvalidTurnsTotal + delta.invalidTurnsTotal)
	doc.Totals.InputTokens = clampNonNegativeInt64(doc.Totals.InputTokens + delta.inputTokens)
	doc.Totals.OutputTokens = clampNonNegativeInt64(doc.Totals.OutputTokens + delta.outputTokens)
	doc.Totals.CacheReadTokens = clampNonNegativeInt64(doc.Totals.CacheReadTokens + delta.cacheReadTokens)
	doc.Totals.CacheWriteTokens = clampNonNegativeInt64(doc.Totals.CacheWriteTokens + delta.cacheWriteTokens)
	doc.Totals.TotalTokens = clampNonNegativeInt64(doc.Totals.TotalTokens + delta.totalTokens)
	doc.Totals.TotalCost = clampNonNegativeFloat64(doc.Totals.TotalCost + delta.totalCost)

	date := at.UTC().Format("2006-01-02")
	for index := range doc.Daily {
		if doc.Daily[index].Date != date {
			continue
		}
		applyUsageDailyDelta(&doc.Daily[index], delta)
		return
	}
	item := usageFileDaily{Date: date}
	applyUsageDailyDelta(&item, delta)
	doc.Daily = append(doc.Daily, item)
}

func applyUsageDailyDelta(item *usageFileDaily, delta usageFileDelta) {
	if item == nil {
		return
	}
	item.ProviderCalls = clampNonNegativeInt64(item.ProviderCalls + delta.providerCalls)
	item.TurnsTotal = clampNonNegativeInt64(item.TurnsTotal + delta.turnsTotal)
	item.ValidTurnsTotal = clampNonNegativeInt64(item.ValidTurnsTotal + delta.validTurnsTotal)
	item.InvalidTurnsTotal = clampNonNegativeInt64(item.InvalidTurnsTotal + delta.invalidTurnsTotal)
	item.InputTokens = clampNonNegativeInt64(item.InputTokens + delta.inputTokens)
	item.OutputTokens = clampNonNegativeInt64(item.OutputTokens + delta.outputTokens)
	item.CacheReadTokens = clampNonNegativeInt64(item.CacheReadTokens + delta.cacheReadTokens)
	item.CacheWriteTokens = clampNonNegativeInt64(item.CacheWriteTokens + delta.cacheWriteTokens)
	item.TotalTokens = clampNonNegativeInt64(item.TotalTokens + delta.totalTokens)
	item.TotalCost = clampNonNegativeFloat64(item.TotalCost + delta.totalCost)
}

func clampNonNegativeInt64(value int64) int64 {
	if value < 0 {
		return 0
	}
	return value
}

func nonNegativeInt64(value int64) int64 {
	if value < 0 {
		return 0
	}
	return value
}

func nonNegativeFloat64(value float64) float64 {
	if value < 0 {
		return 0
	}
	return value
}

func clampNonNegativeFloat64(value float64) float64 {
	if value < 0 {
		return 0
	}
	return value
}

func normalizeUsageOperation(value string) string {
	if strings.EqualFold(strings.TrimSpace(value), "delete") {
		return "delete"
	}
	return "upsert"
}
