import {
  AudioWaveform,
  Cpu,
  Database,
  type LucideIcon,
  Mic,
  Radio,
  SlidersHorizontal,
  Sparkles,
} from "lucide-react";

export interface NavEntry {
  icon: LucideIcon;
  label: string;
  to: string;
  blurb: string;
  badge?: string;
}

export interface NavSection {
  title?: string;
  items: NavEntry[];
}

export const NAV_SECTIONS: NavSection[] = [
  {
    title: "Studio",
    items: [
      {
        icon: Sparkles,
        label: "Convert Audio",
        to: "/inference",
        blurb: "Convert audio files single or batch",
      },
      { icon: Radio, label: "Realtime", to: "/realtime", blurb: "Live microphone voice conversion" },
      { icon: Mic, label: "Text to Speech", to: "/tts", blurb: "Synthesize speech and convert voice" },
    ],
  },
  {
    title: "Tools",
    items: [
      {
        icon: AudioWaveform,
        label: "Audio Separator",
        to: "/audio-separator",
        blurb: "Split vocals, instrumental and stems",
      },
      {
        icon: SlidersHorizontal,
        label: "Audio Tools",
        to: "/extra",
        blurb: "Audio analyzer and pitch extractor",
      },
    ],
  },
  {
    title: "Models & Training",
    items: [
      { icon: Database, label: "Voices", to: "/models", blurb: "Manage installed voice models and weights" },
      { icon: Cpu, label: "Training", to: "/train", blurb: "Preprocess, extract, train, and index" },
    ],
  },
];

export const MENU: NavEntry[] = NAV_SECTIONS.flatMap((s) => s.items);

export const LAST_WORKSPACE_KEY = "applio:last-workspace";

export const WORKSPACE_ROUTES = new Set(MENU.map((item) => item.to));

export const SETTINGS_ROUTES = new Set(["/settings", "/bridge-mode", "/api-access", "/your-data"]);

export function currentNavigation(pathname: string, href: string): "page" | "location" | undefined {
  if (pathname === href) return "page";
  if (href === "/models" && pathname === "/voice-blender") return "location";
  if (href === "/train" && pathname === "/tensorboard") return "location";
  if (href === "/settings" && SETTINGS_ROUTES.has(pathname)) return "location";
  if (href === "/jobs" && pathname.startsWith("/jobs/")) return "location";
}

export interface RouteContext {
  group?: string;
  label: string;
}

export function resolveRouteContext(pathname: string): RouteContext {
  for (const section of NAV_SECTIONS) {
    for (const item of section.items) {
      if (item.to === pathname) {
        return { group: section.title, label: item.label };
      }
    }
  }
  if (pathname === "/voice-blender") return { group: "Models & Training", label: "Voice Blender" };
  if (pathname === "/tensorboard") return { group: "Models & Training", label: "TensorBoard" };
  if (pathname === "/jobs" || pathname.startsWith("/jobs/")) return { label: "Job history" };
  if (pathname === "/settings") return { label: "Settings" };
  if (pathname === "/bridge-mode") return { group: "Settings", label: "Bridge Mode" };
  if (pathname === "/api-access") return { group: "Settings", label: "API & Workflows" };
  if (pathname === "/your-data") return { group: "Settings", label: "Your data & privacy" };
  if (pathname === "/report") return { group: "Help", label: "Report a Bug" };
  if (pathname === "/setup") return { label: "Setup" };
  return { label: "System Diagnostics" };
}

// These host pages remain usable before engine dependencies are installed.
export const SETUP_OPTIONAL_ROUTES = new Set([
  "/",
  "/setup",
  "/settings",
  "/bridge-mode",
  "/report",
  "/api-access",
  "/your-data",
]);
