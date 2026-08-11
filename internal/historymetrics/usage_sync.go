package historymetrics

import (
	"fmt"
	"sort"
	"strings"
	"time"
)

// UsageSyncState is the durable authorization-server cursor for one license bucket.
type UsageSyncState struct {
	SnapshotID   string    `json:"snapshot_id"`
	LastSeq      int64     `json:"last_seq"`
	ServerMaxSeq int64     `json:"server_max_seq"`
	SyncedAt     time.Time `json:"synced_at"`
}

type UsageMergeResult struct {
	Merged       int
	Deduplicated int
	Deleted      int
}

func LoadUsageSyncState(path string) (UsageSyncState, bool, error) {
	doc, err := loadUsageDocument(path)
	if err != nil {
		return UsageSyncState{}, false, err
	}
	if doc.RemoteSync == nil || strings.TrimSpace(doc.RemoteSync.SnapshotID) == "" {
		return UsageSyncState{}, false, nil
	}
	state := *doc.RemoteSync
	state.SnapshotID = strings.TrimSpace(state.SnapshotID)
	if state.LastSeq < 0 {
		return UsageSyncState{}, false, fmt.Errorf("usage sync last_seq must not be negative")
	}
	return state, true, nil
}

// MergeUsageDelta applies one ordered incremental batch and advances the cursor
// only in the same atomic file replacement as the merged records.
func MergeUsageDelta(path string, records []UsageRecord, syncState UsageSyncState) (UsageMergeResult, error) {
	trimmedPath := strings.TrimSpace(path)
	if trimmedPath == "" {
		return UsageMergeResult{}, nil
	}
	normalizedState := normalizedUsageSyncState(syncState)
	if normalizedState == nil {
		return UsageMergeResult{}, fmt.Errorf("usage sync snapshot_id is required")
	}
	doc, err := loadUsageDocument(trimmedPath)
	if err != nil {
		return UsageMergeResult{}, err
	}
	if doc.RemoteSync == nil || strings.TrimSpace(doc.RemoteSync.SnapshotID) == "" {
		return UsageMergeResult{}, fmt.Errorf("usage cache has no incremental cursor")
	}
	if strings.TrimSpace(doc.RemoteSync.SnapshotID) != normalizedState.SnapshotID {
		return UsageMergeResult{}, fmt.Errorf("usage snapshot_id mismatch")
	}
	if doc.EventIndex == nil {
		doc.EventIndex = buildUsageEventIndex(doc.RecentEvents)
	}

	ordered := append([]UsageRecord(nil), records...)
	sort.SliceStable(ordered, func(i, j int) bool {
		return ordered[i].ChangeSeq < ordered[j].ChangeSeq
	})
	result := UsageMergeResult{}
	for _, record := range ordered {
		event, ok := usageEventFromRecord(record)
		if !ok {
			continue
		}
		oldEvent, found := doc.EventIndex[event.EventID]
		if found && !usageEventIsNewer(event, oldEvent) {
			result.Deduplicated++
			continue
		}
		if found && normalizeUsageOperation(oldEvent.Op) != "delete" {
			applyUsageFileDelta(&doc, oldEvent.At, negateUsageFileDelta(usageFileEventDelta(oldEvent)))
		}
		if normalizeUsageOperation(event.Op) == "delete" {
			doc.EventIndex[event.EventID] = event
			doc.RecentEvents = removeRecentUsageEvent(doc.RecentEvents, event.EventID)
			result.Deleted++
			continue
		}
		applyUsageFileDelta(&doc, event.At, usageFileEventDelta(event))
		doc.EventIndex[event.EventID] = event
		doc.RecentEvents = upsertRecentUsageEvent(doc.RecentEvents, event)
		result.Merged++
	}

	sort.SliceStable(doc.RecentEvents, func(i, j int) bool {
		left := doc.RecentEvents[i]
		right := doc.RecentEvents[j]
		if left.At.Equal(right.At) {
			return left.ChangeSeq > right.ChangeSeq
		}
		return left.At.After(right.At)
	})
	doc.RecentEvents = trimRecentUsageEvents(doc.RecentEvents, usageRecentEventLimit)
	doc.SchemaVersion = usageFileSchemaVersion
	doc.Source = "authorization_server"
	doc.UpdatedAt = time.Now().UTC()
	doc.RemoteSync = normalizedState
	if err := writeUsageDocument(trimmedPath, doc); err != nil {
		return UsageMergeResult{}, err
	}
	return result, nil
}

func normalizedUsageSyncState(value UsageSyncState) *UsageSyncState {
	value.SnapshotID = strings.TrimSpace(value.SnapshotID)
	if value.SnapshotID == "" {
		return nil
	}
	if value.LastSeq < 0 {
		value.LastSeq = 0
	}
	if value.ServerMaxSeq < value.LastSeq {
		value.ServerMaxSeq = value.LastSeq
	}
	if value.SyncedAt.IsZero() {
		value.SyncedAt = time.Now().UTC()
	} else {
		value.SyncedAt = value.SyncedAt.UTC()
	}
	return &value
}

func usageEventIsNewer(incoming usageFileEvent, current usageFileEvent) bool {
	if incoming.ChangeSeq > 0 || current.ChangeSeq > 0 {
		return incoming.ChangeSeq > current.ChangeSeq
	}
	if incoming.RecordVersion != current.RecordVersion {
		return incoming.RecordVersion > current.RecordVersion
	}
	return incoming.UpdatedAt.After(current.UpdatedAt)
}

func upsertRecentUsageEvent(items []usageFileEvent, event usageFileEvent) []usageFileEvent {
	next := make([]usageFileEvent, 0, len(items)+1)
	next = append(next, event)
	for _, item := range items {
		if strings.TrimSpace(item.EventID) == strings.TrimSpace(event.EventID) {
			continue
		}
		next = append(next, item)
	}
	return next
}

func removeRecentUsageEvent(items []usageFileEvent, eventID string) []usageFileEvent {
	trimmedID := strings.TrimSpace(eventID)
	next := make([]usageFileEvent, 0, len(items))
	for _, item := range items {
		if strings.TrimSpace(item.EventID) == trimmedID {
			continue
		}
		next = append(next, item)
	}
	return next
}
