import { invoke, isTauri } from "@tauri-apps/api/core";

let flatpakPromise: Promise<boolean> | null = null;

export function isFlatpak(): Promise<boolean> {
  if (!isTauri()) return Promise.resolve(false);
  if (!flatpakPromise) {
    flatpakPromise = invoke<boolean>("is_flatpak").catch((cause: unknown) => {
      flatpakPromise = null;
      throw cause;
    });
  }
  return flatpakPromise;
}

export async function openCaInstallTerminal(command: string): Promise<void> {
  if (await isFlatpak()) {
    await invoke("open_flatpak_ca_install_terminal");
  } else {
    await invoke("open_terminal_with_command", { command });
  }
}
