package buildinfo

import "strings"

const defaultVersion = "1.0.49-beta"

// Version is injected at build time from build/config.yml.
var Version = defaultVersion

func CurrentVersion() string {
	version := strings.TrimSpace(strings.TrimPrefix(Version, "v"))
	if version == "" || version == "0.0.0" {
		return defaultVersion
	}
	return version
}

func ReleaseTag() string {
	return "v" + CurrentVersion()
}
