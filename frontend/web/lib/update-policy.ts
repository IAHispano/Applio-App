export const DEFERRED_UPDATE_KEY = "applio:update-deferred-version";
export const EXPERIMENTAL_UPDATES_KEY = "applio:update-experimental-enabled";
export const UPDATE_CHANNEL_KEY = "applio:update-channel";

export interface UpdateChannel {
  id: string;
  label: string;
  branch: string;
  prerelease: boolean;
  hasBuild?: boolean;
}

export const RELEASE_CHANNEL: UpdateChannel = {
  id: "release",
  label: "Release",
  branch: "main",
  prerelease: false,
  hasBuild: true,
};

export interface VersionCheckData {
  local: string;
  latest: string;
  status: "up-to-date" | "behind" | "ahead" | "unknown";
  versionsBehind: number;
  isOutdated: boolean;
  isDev?: boolean;
  releaseNotes?: string;
  htmlUrl?: string;
  downloadUrl?: string;
}

export interface DesktopUpdaterState {
  status:
    | "idle"
    | "checking"
    | "available"
    | "not-available"
    | "downloading"
    | "downloaded"
    | "error"
    | "dev-mode";
  version?: string;
  percent?: number;
  message?: string;
  releaseNotes?: string;
  channel?: string;
}

export interface DesktopUpdater {
  getStatus: () => Promise<DesktopUpdaterState>;
  getChannels?: () => Promise<{ channels: UpdateChannel[] }>;
  check: (channel?: string, allowDowngrade?: boolean) => Promise<DesktopUpdaterState>;
  download: () => Promise<DesktopUpdaterState>;
  quitAndInstall: () => Promise<unknown>;
  onStatusChange: (callback: (state: DesktopUpdaterState) => void) => () => void;
}

export function readExperimentalUpdates(): boolean {
  if (typeof window === "undefined") return false;
  try {
    return localStorage.getItem(EXPERIMENTAL_UPDATES_KEY) === "true";
  } catch {
    return false;
  }
}

export function writeExperimentalUpdates(enabled: boolean): void {
  if (typeof window === "undefined") return;
  try {
    localStorage.setItem(EXPERIMENTAL_UPDATES_KEY, enabled ? "true" : "false");
    if (!enabled) localStorage.setItem(UPDATE_CHANNEL_KEY, RELEASE_CHANNEL.id);
  } catch {
    /* ignore unavailable storage */
  }
}

export function readUpdateChannel(): string {
  if (typeof window === "undefined") return RELEASE_CHANNEL.id;
  try {
    return localStorage.getItem(UPDATE_CHANNEL_KEY) || RELEASE_CHANNEL.id;
  } catch {
    return RELEASE_CHANNEL.id;
  }
}

export function writeUpdateChannel(channelId: string): void {
  if (typeof window === "undefined") return;
  try {
    localStorage.setItem(UPDATE_CHANNEL_KEY, channelId || RELEASE_CHANNEL.id);
  } catch {
    /* ignore unavailable storage */
  }
}

export function desktopUpdater(): DesktopUpdater | undefined {
  if (typeof window === "undefined") return undefined;
  return (window as unknown as { applio?: { updater?: DesktopUpdater } }).applio?.updater;
}

function normalized(version: string): string {
  return version.trim().replace(/^[vV]/, "");
}

export function shouldPromptForUpdate(latest: string, deferred: string | null): boolean {
  return !!latest && (!deferred || normalized(latest) !== normalized(deferred));
}

export function updateIsDeferred(latest: string): boolean {
  try {
    return !shouldPromptForUpdate(latest, localStorage.getItem(DEFERRED_UPDATE_KEY));
  } catch {
    return false;
  }
}

export function deferUpdate(version: string): void {
  try {
    localStorage.setItem(DEFERRED_UPDATE_KEY, normalized(version));
  } catch {
    // Storage can be disabled; the current dialog still closes.
  }
}

export function releaseLinks(repository: string, local: string, latest: string) {
  const version = (value: string) => {
    const clean = normalized(value);
    return /^\d+\.\d+\.\d+(?:-[\w.-]+)?(?:\+[\w.-]+)?$/.test(clean) ? `v${clean}` : null;
  };
  const from = version(local);
  const to = version(latest);
  return {
    release: to ? `${repository}/releases/tag/${encodeURIComponent(to)}` : `${repository}/releases`,
    compare:
      from && to && from !== to
        ? `${repository}/compare/${encodeURIComponent(from)}...${encodeURIComponent(to)}`
        : null,
  };
}

/** Render release Markdown as text and explicit links, without trusting HTML. */
export function releaseNoteParts(
  line: string,
  repository: string,
): { key: string; text: string; href?: string }[] {
  const parts: { key: string; text: string; href?: string }[] = [];
  const links = /\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)/g;
  let offset = 0;
  for (const match of line.matchAll(links)) {
    if (match.index > offset) parts.push({ key: `text-${offset}`, text: line.slice(offset, match.index) });
    const text = match[1].replace(/^`|`$/g, "");
    parts.push({
      key: `link-${match.index}`,
      text,
      ...(match[2].startsWith(`${repository}/`) ? { href: match[2] } : {}),
    });
    offset = match.index + match[0].length;
  }
  if (offset < line.length) parts.push({ key: `text-${offset}`, text: line.slice(offset) });
  return parts;
}
