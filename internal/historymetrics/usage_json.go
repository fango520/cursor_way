package historymetrics

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"sort"
	"strings"
	"time"
)

const usageFileSchemaVersion = 3

type usageFileDocument struct {
	SchemaVersion int                       `json:"schema_version"`
	Source        string                    `json:"source,omitempty"`
	UpdatedAt     time.Time                 `json:"updated_at"`
	RemoteSync    *UsageSyncState           `json:"remote_sync,omitempty"`
	Totals        usageFileTotals           `json:"totals"`
	Daily         []usageFileDaily          `json:"daily"`
	RecentEvents  []usageFileEvent          `json:"recent_events"`
	EventIndex    map[string]usageFileEvent `json:"event_index,omitempty"`
}

// UsageFileIsServerSnapshot reports whether the cache was written from an
// authorization-server snapshot rather than by an older local recorder.
func UsageFileIsServerSnapshot(path string) bool {
	doc, err := loadUsageDocument(path)
	return err == nil && strings.EqualFold(strings.TrimSpace(doc.Source), "authorization_server")
}

type usageFileTotals struct {
	ProviderCalls     int64   `json:"provider_calls"`
	TurnsTotal        int64   `json:"turns_total"`
	ValidTurnsTotal   int64   `json:"valid_turns_total"`
	InvalidTurnsTotal int64   `json:"invalid_turns_total"`
	InputTokens       int64   `json:"input_tokens"`
	OutputTokens      int64   `json:"output_tokens"`
	CacheReadTokens   int64   `json:"cache_read_tokens"`
	CacheWriteTokens  int64   `json:"cache_write_tokens"`
	TotalTokens       int64   `json:"total_tokens"`
	TotalCost         float64 `json:"total_cost,omitempty"`
}

type usageFileDaily struct {
	Date              string  `json:"date"`
	ProviderCalls     int64   `json:"provider_calls"`
	TurnsTotal        int64   `json:"turns_total"`
	ValidTurnsTotal   int64   `json:"valid_turns_total"`
	InvalidTurnsTotal int64   `json:"invalid_turns_total"`
	InputTokens       int64   `json:"input_tokens"`
	OutputTokens      int64   `json:"output_tokens"`
	CacheReadTokens   int64   `json:"cache_read_tokens"`
	CacheWriteTokens  int64   `json:"cache_write_tokens"`
	TotalTokens       int64   `json:"total_tokens"`
	TotalCost         float64 `json:"total_cost,omitempty"`
}

type usageFileEvent struct {
	EventID          string    `json:"event_id"`
	ChangeSeq        int64     `json:"change_seq,omitempty"`
	RecordVersion    int       `json:"record_version,omitempty"`
	Op               string    `json:"op,omitempty"`
	Kind             string    `json:"kind,omitempty"`
	Status           string    `json:"status,omitempty"`
	At               time.Time `json:"at"`
	UpdatedAt        time.Time `json:"updated_at,omitempty"`
	Provider         string    `json:"provider,omitempty"`
	RuntimeModelID   string    `json:"runtime_model_id,omitempty"`
	RequestID        string    `json:"request_id,omitempty"`
	ModelCallID      string    `json:"model_call_id,omitempty"`
	ConversationID   string    `json:"conversation_id,omitempty"`
	InputTokens      int64     `json:"input_tokens"`
	OutputTokens     int64     `json:"output_tokens"`
	CacheReadTokens  int64     `json:"cache_read_tokens"`
	CacheWriteTokens int64     `json:"cache_write_tokens"`
	TotalTokens      int64     `json:"total_tokens"`
	TotalCost        float64   `json:"total_cost,omitempty"`
	UsagePresent     bool      `json:"usage_present"`
}

type UsageRecordsQuery struct {
	Page           int
	PageSize       int
	StartTime      string
	EndTime        string
	RequestID      string
	ConversationID string
	RuntimeModelID string
}

type UsageRecord struct {
	EventID          string  `json:"eventId,omitempty"`
	ChangeSeq        int64   `json:"changeSeq,omitempty"`
	RecordVersion    int     `json:"recordVersion,omitempty"`
	Op               string  `json:"op,omitempty"`
	CreatedAt        string  `json:"createdAt"`
	UpdatedAt        string  `json:"updatedAt,omitempty"`
	Kind             string  `json:"kind"`
	Status           string  `json:"status,omitempty"`
	Provider         string  `json:"provider,omitempty"`
	RuntimeModelID   string  `json:"runtimeModelId,omitempty"`
	RequestID        string  `json:"requestId"`
	ModelCallID      string  `json:"modelCallId,omitempty"`
	ConversationID   string  `json:"conversationId,omitempty"`
	InputTokens      int64   `json:"inputTokens"`
	OutputTokens     int64   `json:"outputTokens"`
	CacheReadTokens  int64   `json:"cacheReadTokens"`
	CacheWriteTokens int64   `json:"cacheWriteTokens"`
	TotalTokens      int64   `json:"totalTokens"`
	TotalCost        float64 `json:"totalCost"`
	DurationMS       int64   `json:"durationMs"`
	UsagePresent     bool    `json:"usagePresent"`
}

type UsageRecordsSummary struct {
	Available          bool    `json:"available"`
	ProviderCallsTotal int64   `json:"providerCallsTotal"`
	TurnsTotal         int64   `json:"turnsTotal"`
	ValidTurnsTotal    int64   `json:"validTurnsTotal"`
	InvalidTurnsTotal  int64   `json:"invalidTurnsTotal"`
	RequestCount       int64   `json:"requestCount"`
	InputTokens        int64   `json:"inputTokens"`
	OutputTokens       int64   `json:"outputTokens"`
	CacheReadTokens    int64   `json:"cacheReadTokens"`
	CacheWriteTokens   int64   `json:"cacheWriteTokens"`
	TotalTokens        int64   `json:"totalTokens"`
	CacheHitRate       float64 `json:"cacheHitRate"`
	TotalCost          float64 `json:"totalCost"`
}

type UsageRecordsData struct {
	Items    []UsageRecord       `json:"items"`
	Total    int                 `json:"total"`
	Page     int                 `json:"page"`
	PageSize int                 `json:"pageSize"`
	Summary  UsageRecordsSummary `json:"summary"`
}

func LoadUsageSummary(path string) (Summary, error) {
	doc, err := loadUsageDocument(path)
	if err != nil {
		return Summary{}, err
	}
	totals := Totals{
		InputTokens:        doc.Totals.InputTokens,
		OutputTokens:       doc.Totals.OutputTokens,
		CacheReadTokens:    doc.Totals.CacheReadTokens,
		CacheWriteTokens:   doc.Totals.CacheWriteTokens,
		PromptTokensTotal:  doc.Totals.InputTokens + doc.Totals.CacheReadTokens + doc.Totals.CacheWriteTokens,
		RequestTokensTotal: canonicalTotalTokens(doc.Totals.InputTokens, doc.Totals.OutputTokens, doc.Totals.CacheReadTokens, doc.Totals.CacheWriteTokens),
	}
	return Summary{
		ProviderCallsTotal: int(doc.Totals.ProviderCalls),
		TurnsTotal:         int(doc.Totals.TurnsTotal),
		ValidTurnsTotal:    int(doc.Totals.ValidTurnsTotal),
		InvalidTurnsTotal:  int(doc.Totals.InvalidTurnsTotal),
		OutputTokens:       totals.OutputTokens,
		RequestTokensTotal: totals.RequestTokensTotal,
		PromptTokensTotal:  totals.PromptTokensTotal,
		CacheReadTokens:    totals.CacheReadTokens,
		CacheWriteTokens:   totals.CacheWriteTokens,
		CacheHitRate:       cacheHitRateFromTotals(totals),
	}, nil
}

func LoadUsageRecords(path string, query UsageRecordsQuery) (UsageRecordsData, error) {
	page := query.Page
	if page <= 0 {
		page = 1
	}
	pageSize := query.PageSize
	if pageSize <= 0 {
		pageSize = 20
	}
	if pageSize > 100 {
		pageSize = 100
	}
	doc, err := loadUsageDocument(path)
	if err != nil {
		return UsageRecordsData{}, err
	}
	items := make([]UsageRecord, 0, len(doc.RecentEvents))
	startAt, startOK := parseUsageTime(query.StartTime)
	endAt, endOK := parseUsageTime(query.EndTime)
	requestID := strings.TrimSpace(query.RequestID)
	conversationID := strings.TrimSpace(query.ConversationID)
	runtimeModelID := strings.TrimSpace(query.RuntimeModelID)
	for _, event := range doc.RecentEvents {
		if normalizeUsageEventKind(event.Kind) != "provider_call" {
			continue
		}
		if requestID != "" && !strings.Contains(strings.TrimSpace(event.RequestID), requestID) {
			continue
		}
		if conversationID != "" && !strings.Contains(strings.TrimSpace(event.ConversationID), conversationID) {
			continue
		}
		if runtimeModelID != "" && !strings.Contains(strings.TrimSpace(event.RuntimeModelID), runtimeModelID) {
			continue
		}
		if startOK && event.At.Before(startAt) {
			continue
		}
		if endOK && event.At.After(endAt) {
			continue
		}
		items = append(items, usageRecordFromEvent(event))
	}
	sort.SliceStable(items, func(i, j int) bool {
		left := items[i]
		right := items[j]
		leftTime, _ := time.Parse(time.RFC3339Nano, strings.TrimSpace(left.CreatedAt))
		if leftTime.IsZero() {
			leftTime, _ = time.Parse(time.RFC3339, strings.TrimSpace(left.CreatedAt))
		}
		rightTime, _ := time.Parse(time.RFC3339Nano, strings.TrimSpace(right.CreatedAt))
		if rightTime.IsZero() {
			rightTime, _ = time.Parse(time.RFC3339, strings.TrimSpace(right.CreatedAt))
		}
		if leftTime.Equal(rightTime) {
			return strings.TrimSpace(left.RequestID) > strings.TrimSpace(right.RequestID)
		}
		return leftTime.After(rightTime)
	})
	total := len(items)
	startIndex := (page - 1) * pageSize
	if startIndex > total {
		startIndex = total
	}
	endIndex := startIndex + pageSize
	if endIndex > total {
		endIndex = total
	}
	pageItems := items[startIndex:endIndex]
	return UsageRecordsData{
		Items:    pageItems,
		Total:    total,
		Page:     page,
		PageSize: pageSize,
		Summary: UsageRecordsSummary{
			Available:          total > 0 || doc.Totals.ProviderCalls > 0 || doc.Totals.TotalTokens > 0,
			ProviderCallsTotal: doc.Totals.ProviderCalls,
			TurnsTotal:         doc.Totals.TurnsTotal,
			ValidTurnsTotal:    doc.Totals.ValidTurnsTotal,
			InvalidTurnsTotal:  doc.Totals.InvalidTurnsTotal,
			RequestCount:       int64(total),
			InputTokens:        doc.Totals.InputTokens,
			OutputTokens:       doc.Totals.OutputTokens,
			CacheReadTokens:    doc.Totals.CacheReadTokens,
			CacheWriteTokens:   doc.Totals.CacheWriteTokens,
			TotalTokens:        canonicalTotalTokens(doc.Totals.InputTokens, doc.Totals.OutputTokens, doc.Totals.CacheReadTokens, doc.Totals.CacheWriteTokens),
			CacheHitRate: percentageFromTokens(
				doc.Totals.CacheReadTokens+doc.Totals.CacheWriteTokens,
				doc.Totals.InputTokens+doc.Totals.CacheReadTokens+doc.Totals.CacheWriteTokens,
			),
			TotalCost: doc.Totals.TotalCost,
		},
	}, nil
}

func loadUsageDocument(path string) (usageFileDocument, error) {
	trimmed := strings.TrimSpace(path)
	if trimmed == "" {
		return usageFileDocument{
			SchemaVersion: usageFileSchemaVersion,
			Daily:         make([]usageFileDaily, 0),
			RecentEvents:  make([]usageFileEvent, 0),
			EventIndex:    make(map[string]usageFileEvent),
		}, nil
	}
	body, err := os.ReadFile(trimmed)
	if err != nil {
		if errors.Is(err, os.ErrNotExist) {
			return usageFileDocument{
				SchemaVersion: usageFileSchemaVersion,
				Daily:         make([]usageFileDaily, 0),
				RecentEvents:  make([]usageFileEvent, 0),
				EventIndex:    make(map[string]usageFileEvent),
			}, nil
		}
		return usageFileDocument{}, fmt.Errorf("read usage file: %w", err)
	}
	var doc usageFileDocument
	if err := json.Unmarshal(body, &doc); err != nil {
		return usageFileDocument{}, fmt.Errorf("decode usage file: %w", err)
	}
	if doc.SchemaVersion == 0 {
		doc.SchemaVersion = 1
	}
	normalizeUsageDocumentTokenTotals(&doc)
	return doc, nil
}

func normalizeUsageDocumentTokenTotals(doc *usageFileDocument) {
	if doc == nil {
		return
	}
	doc.Totals.TotalTokens = canonicalTotalTokens(
		doc.Totals.InputTokens,
		doc.Totals.OutputTokens,
		doc.Totals.CacheReadTokens,
		doc.Totals.CacheWriteTokens,
	)
	for index := range doc.Daily {
		doc.Daily[index].TotalTokens = canonicalTotalTokens(
			doc.Daily[index].InputTokens,
			doc.Daily[index].OutputTokens,
			doc.Daily[index].CacheReadTokens,
			doc.Daily[index].CacheWriteTokens,
		)
	}
	for eventID, event := range doc.EventIndex {
		event.TotalTokens = canonicalTotalTokens(event.InputTokens, event.OutputTokens, event.CacheReadTokens, event.CacheWriteTokens)
		doc.EventIndex[eventID] = event
	}
	for index := range doc.RecentEvents {
		doc.RecentEvents[index].TotalTokens = canonicalTotalTokens(
			doc.RecentEvents[index].InputTokens,
			doc.RecentEvents[index].OutputTokens,
			doc.RecentEvents[index].CacheReadTokens,
			doc.RecentEvents[index].CacheWriteTokens,
		)
	}
}

func parseUsageTime(value string) (time.Time, bool) {
	trimmed := strings.TrimSpace(value)
	if trimmed == "" {
		return time.Time{}, false
	}
	layouts := []string{
		time.RFC3339Nano,
		time.RFC3339,
		"2006-01-02 15:04:05",
		"2006-01-02 15:04",
		"2006-01-02",
	}
	for _, layout := range layouts {
		if parsed, err := time.ParseInLocation(layout, trimmed, time.Local); err == nil {
			return parsed, true
		}
	}
	return time.Time{}, false
}

func normalizeUsageEventKind(kind string) string {
	switch strings.TrimSpace(kind) {
	case "turn_finalized":
		return "turn_finalized"
	default:
		return "provider_call"
	}
}

func usageRecordFromEvent(event usageFileEvent) UsageRecord {
	totalTokens := canonicalTotalTokens(event.InputTokens, event.OutputTokens, event.CacheReadTokens, event.CacheWriteTokens)
	updatedAt := ""
	if !event.UpdatedAt.IsZero() {
		updatedAt = event.UpdatedAt.UTC().Format(time.RFC3339Nano)
	}
	return UsageRecord{
		EventID:          strings.TrimSpace(event.EventID),
		ChangeSeq:        event.ChangeSeq,
		RecordVersion:    event.RecordVersion,
		Op:               strings.TrimSpace(event.Op),
		CreatedAt:        event.At.UTC().Format(time.RFC3339Nano),
		UpdatedAt:        updatedAt,
		Kind:             strings.TrimSpace(event.Kind),
		Status:           strings.TrimSpace(event.Status),
		Provider:         strings.TrimSpace(event.Provider),
		RuntimeModelID:   strings.TrimSpace(event.RuntimeModelID),
		RequestID:        strings.TrimSpace(event.RequestID),
		ModelCallID:      strings.TrimSpace(event.ModelCallID),
		ConversationID:   strings.TrimSpace(event.ConversationID),
		InputTokens:      event.InputTokens,
		OutputTokens:     event.OutputTokens,
		CacheReadTokens:  event.CacheReadTokens,
		CacheWriteTokens: event.CacheWriteTokens,
		TotalTokens:      totalTokens,
		TotalCost:        event.TotalCost,
		DurationMS:       0,
		UsagePresent:     event.UsagePresent,
	}
}

func percentageFromTokens(numerator int64, denominator int64) float64 {
	if denominator <= 0 {
		return 0
	}
	return float64(numerator) / float64(denominator)
}
