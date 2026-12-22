"use client";

import { useEffect, useState } from "react";

export type NavLayout = "topbar" | "sidebar";

export const NAV_LAYOUT_KEY = "applio:nav-layout";
const NAV_LAYOUT_EVENT = "applio:nav-layout-changed";

export function readNavLayout(): NavLayout {
  if (typeof window === "undefined") return "topbar";
  try {
    return window.localStorage.getItem(NAV_LAYOUT_KEY) === "sidebar" ? "sidebar" : "topbar";
  } catch {
    return "topbar";
  }
}

export function writeNavLayout(layout: NavLayout): void {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.setItem(NAV_LAYOUT_KEY, layout);
  } catch {
    /* ignore unavailable storage */
  }
  window.dispatchEvent(new Event(NAV_LAYOUT_EVENT));
}

export function useNavLayout(): [NavLayout, (layout: NavLayout) => void] {
  const [layout, setLayout] = useState<NavLayout>("topbar");

  useEffect(() => {
    setLayout(readNavLayout());
    const sync = () => setLayout(readNavLayout());
    const onStorage = (event: StorageEvent) => {
      if (event.key === null || event.key === NAV_LAYOUT_KEY) sync();
    };
    window.addEventListener(NAV_LAYOUT_EVENT, sync);
    window.addEventListener("storage", onStorage);
    return () => {
      window.removeEventListener(NAV_LAYOUT_EVENT, sync);
      window.removeEventListener("storage", onStorage);
    };
  }, []);

  return [layout, writeNavLayout];
}
