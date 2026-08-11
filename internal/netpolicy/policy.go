package netpolicy

import (
	"net"
	"net/url"
	"strings"
)

const (
	LicenseHost    = "cursor.vei1.com"
	ModelHost      = "api.xai.vin"
	CursorRootHost = "cursor.sh"
	WebSearchHost  = "html.duckduckgo.com"
)

// IsAllowedExternalURL reports whether an outbound URL belongs to one of the
// explicitly supported services. DuckDuckGo remains enabled for the Agent
// web-search tool until it is intentionally removed.
func IsAllowedExternalURL(rawURL *url.URL) bool {
	if rawURL == nil {
		return false
	}
	if rawURL.Scheme != "http" && rawURL.Scheme != "https" {
		return false
	}
	return IsAllowedExternalHost(rawURL.Hostname())
}

// IsAllowedExternalHost reports whether a host is part of the external
// network allowlist. Loopback addresses are accepted for the local backend.
func IsAllowedExternalHost(rawHost string) bool {
	host := normalizeHost(rawHost)
	if host == "" {
		return false
	}
	if isLoopbackHost(host) {
		return true
	}
	switch host {
	case LicenseHost, ModelHost, WebSearchHost:
		return true
	case CursorRootHost:
		return true
	default:
		return strings.HasSuffix(host, "."+CursorRootHost)
	}
}

// IsAllowedModelURL restricts configurable model adapters to the model relay,
// Cursor's own endpoints, or a local loopback service.
func IsAllowedModelURL(rawURL *url.URL) bool {
	if rawURL == nil {
		return false
	}
	if rawURL.Scheme != "http" && rawURL.Scheme != "https" {
		return false
	}
	host := normalizeHost(rawURL.Hostname())
	if isLoopbackHost(host) || host == ModelHost || host == CursorRootHost {
		return true
	}
	return strings.HasSuffix(host, "."+CursorRootHost)
}

func normalizeHost(rawHost string) string {
	host := strings.TrimSpace(strings.ToLower(strings.TrimSuffix(rawHost, ".")))
	if host == "" {
		return ""
	}
	if parsedHost, _, err := net.SplitHostPort(host); err == nil {
		host = strings.TrimSpace(strings.ToLower(parsedHost))
	}
	return strings.Trim(host, "[]")
}

func isLoopbackHost(host string) bool {
	if host == "localhost" {
		return true
	}
	ip := net.ParseIP(host)
	return ip != nil && ip.IsLoopback()
}
