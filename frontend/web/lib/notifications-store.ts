"use client";

import { useSyncExternalStore } from "react";
import type { ToastAction, ToastKind } from "@/lib/toast";

export interface AppNotification {
  id: string;
  kind: ToastKind;
  title?: string;
  text: string;
  createdAt: number;
  read: boolean;
  action?: ToastAction;
  secondaryAction?: ToastAction;
}

interface NotificationsSnapshot {
  items: AppNotification[];
  unreadCount: number;
}

let snapshot: NotificationsSnapshot = {
  items: [],
  unreadCount: 0,
};

const listeners = new Set<() => void>();

function emit() {
  for (const listener of listeners) listener();
}

function update(items: AppNotification[]) {
  const capped = items.slice(0, 30);
  const unreadCount = capped.reduce((acc, item) => acc + (item.read ? 0 : 1), 0);
  snapshot = { items: capped, unreadCount };
  emit();
}

export function pushNotification(entry: Omit<AppNotification, "createdAt" | "read">) {
  const nextItem: AppNotification = {
    ...entry,
    createdAt: Date.now(),
    read: false,
  };
  const filtered = snapshot.items.filter((item) => item.id !== entry.id);
  update([nextItem, ...filtered]);
}

export function markAllNotificationsRead() {
  if (snapshot.unreadCount === 0) return;
  update(snapshot.items.map((item) => (item.read ? item : { ...item, read: true })));
}

export function dismissNotification(id: string) {
  update(snapshot.items.filter((item) => item.id !== id));
}

export function clearNotifications() {
  if (snapshot.items.length === 0) return;
  update([]);
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

const SERVER_SNAPSHOT: NotificationsSnapshot = {
  items: [],
  unreadCount: 0,
};

export function useNotificationsStore(): NotificationsSnapshot {
  return useSyncExternalStore(
    subscribe,
    () => snapshot,
    () => SERVER_SNAPSHOT,
  );
}
