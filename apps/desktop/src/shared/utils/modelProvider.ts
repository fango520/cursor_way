import type { Model } from "../api";

export function modelGroupDisplayName(groupName: string | null | undefined): string | null {
  const name = groupName?.trim();
  if (!name) return null;

  const normalized = name.toLowerCase().replace(/[\s_-]+/g, "");
  return normalized === "kirofree" ? null : name;
}

export function modelProviderName(model: Pick<Model, "group_name" | "base_url">): string {
  const configuredName = modelGroupDisplayName(model.group_name);
  if (configuredName) return configuredName;

  const value = model.base_url.trim();
  try {
    return new URL(value).hostname.toLowerCase() || value;
  } catch {
    try {
      return new URL(`https://${value}`).hostname.toLowerCase() || value;
    } catch {
      return value;
    }
  }
}
