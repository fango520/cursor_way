import { LogicalSize } from "@tauri-apps/api/dpi";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect } from "react";
import { Outlet, useLocation } from "react-router-dom";
import { desktopPlatform } from "../shared/native/platform";
import styles from "./AppFrame.module.scss";
import { AppHeader } from "./AppHeader";

const currentPlatform = desktopPlatform();
document.documentElement.dataset.platform = currentPlatform;

export function AppFrame() {
  const platform = currentPlatform;
  const platformClasses = platform === "windows" ? [styles.windows] : [];
  const nativeDesktop = "__TAURI_INTERNALS__" in window;
  const location = useLocation();
  const compactHome = location.pathname === "/";

  useEffect(() => {
    if (!nativeDesktop || platform === "macos") return;
    const appWindow = getCurrentWindow();
    const [width, height] = compactHome ? [340, 635] : [1100, 720];
    void (async () => {
      if (compactHome && await appWindow.isMaximized()) await appWindow.unmaximize();
      await appWindow.setMaximizable(!compactHome);
      await appWindow.setSize(new LogicalSize(width, height));
      if (compactHome) await appWindow.center();
    })();
  }, [compactHome, nativeDesktop, platform]);

  return (
    <div className={[styles.shell, ...platformClasses].filter(Boolean).join(" ")}>
      <AppHeader platform={platform} nativeDesktop={nativeDesktop} compactHome={compactHome} />
      <Outlet />
    </div>
  );
}
