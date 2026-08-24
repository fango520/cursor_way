package historymetrics

type Summary struct {
	ProviderCallsTotal int      `json:"providerCallsTotal"`
	TurnsTotal         int      `json:"turnsTotal"`
	ValidTurnsTotal    int      `json:"validTurnsTotal"`
	InvalidTurnsTotal  int      `json:"invalidTurnsTotal"`
	OutputTokens       int64    `json:"outputTokens"`
	RequestTokensTotal int64    `json:"requestTokensTotal"`
	PromptTokensTotal  int64    `json:"promptTokensTotal"`
	CacheReadTokens    int64    `json:"cacheReadTokens"`
	CacheWriteTokens   int64    `json:"cacheWriteTokens"`
	CacheHitRate       *float64 `json:"cacheHitRate"`
}

// canonicalTotalTokens keeps total token counts consistent with prompt
// accounting, including cache reads and writes reported separately by the
// provider.
func canonicalTotalTokens(inputTokens, outputTokens, cacheReadTokens, cacheWriteTokens int64) int64 {
	return nonNegativeInt64(inputTokens) +
		nonNegativeInt64(outputTokens) +
		nonNegativeInt64(cacheReadTokens) +
		nonNegativeInt64(cacheWriteTokens)
}

type Totals struct {
	InputTokens        int64
	OutputTokens       int64
	CacheReadTokens    int64
	CacheWriteTokens   int64
	PromptTokensTotal  int64
	RequestTokensTotal int64
}

func cacheHitRateFromTotals(totals Totals) *float64 {
	cacheTokensTotal := totals.CacheReadTokens + totals.CacheWriteTokens
	promptTokensTotal := cacheTokensTotal + totals.InputTokens
	if promptTokensTotal <= 0 {
		return nil
	}
	value := float64(cacheTokensTotal) / float64(promptTokensTotal)
	return &value
}
