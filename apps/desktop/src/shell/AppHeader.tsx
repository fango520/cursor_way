import { useEffect, useState } from "react";
import appIcon from "../../src-tauri/icons/32x32.png";
import appLogo from "../assets/appicon.jpg";
import { currentAppVersion } from "../shared/native/appLifecycle";
import type { DesktopPlatform } from "../shared/native/platform";
import { WindowControls } from "./WindowControls";
import { MacTrafficLights } from "./MacTrafficLights";
import styles from "./AppHeader.module.scss";

type AppHeaderProps = {
  platform: DesktopPlatform;
  nativeDesktop: boolean;
  compactHome: boolean;
};

export function AppHeader({ platform, nativeDesktop, compactHome }: AppHeaderProps) {
  const showMacTrafficLights = !nativeDesktop && platform === "macos";
  const showNativeUi = nativeDesktop && platform !== "macos";
  const [version, setVersion] = useState("…");

  useEffect(() => {
    let disposed = false;
    void currentAppVersion().then((next) => {
      if (!disposed) setVersion(next);
    });
    return () => { disposed = true; };
  }, []);

  return <header className={styles.root}>
    <div className={styles.dragLayer} data-tauri-drag-region aria-hidden="true" />
    <div className={styles.uiLayer}>
      {showMacTrafficLights && <MacTrafficLights />}
      {showNativeUi && <>
        <div className={styles.identity} aria-label="Cursor Way">
          <img src={appLogo || appIcon} alt="" />
          <span>Cursor Way v{version}</span>
        </div>
        <WindowControls allowMaximize={!compactHome} />
      </>}
    </div>
  </header>;
}
