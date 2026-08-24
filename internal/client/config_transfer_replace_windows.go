//go:build windows

package client

import "golang.org/x/sys/windows"

func replaceExportFile(sourcePath, targetPath string) error {
	s, err := windows.UTF16PtrFromString(sourcePath)
	if err != nil {
		return err
	}
	t, err := windows.UTF16PtrFromString(targetPath)
	if err != nil {
		return err
	}
	return windows.MoveFileEx(s, t, windows.MOVEFILE_REPLACE_EXISTING|windows.MOVEFILE_WRITE_THROUGH)
}
