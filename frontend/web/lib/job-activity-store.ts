"use client";

import { useSyncExternalStore } from "react";
import type { JobActivity } from "@/lib/job-notifications";

export interface JobActivitySnapshot {
  jobs: JobActivity[];
  dismissedFailures: string[];
  connected: boolean;
}

const DISMISSED_KEY = "applio:dismissed-failed-jobs";

function readDismissed(): string[] {
  if (typeof window === "undefined") return [];
  try {
    const raw = window.sessionStorage.getItem(DISMISSED_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed.filter((id): id is string => typeof id === "string") : [];
  } catch {
    return [];
  }
}

function persistDismissed(ids: string[]) {
  if (typeof window === "undefined") return;
  try {
    window.sessionStorage.setItem(DISMISSED_KEY, JSON.stringify(ids.slice(-100)));
  } catch {
    /* ignore storage failures */
  }
}

let state: JobActivitySnapshot = {
  jobs: [],
  dismissedFailures: [],
  connected: false,
};

let hydratedDismissed = false;
const listeners = new Set<() => void>();

function ensureDismissedHydrated() {
  if (hydratedDismissed || typeof window === "undefined") return;
  hydratedDismissed = true;
  const saved = readDismissed();
  if (saved.length > 0) {
    state = { ...state, dismissedFailures: saved };
  }
}

function emit() {
  for (const listener of listeners) listener();
}

function sortJobs(jobs: JobActivity[]): JobActivity[] {
  return [...jobs].sort((a, b) => {
    const rank = (status: JobActivity["status"]) =>
      status === "running" ? 0 : status === "queued" ? 1 : status === "error" ? 2 : 3;
    const diff = rank(a.status) - rank(b.status);
    if (diff !== 0) return diff;
    return Date.parse(b.createdAt) - Date.parse(a.createdAt);
  });
}

export function setJobActivitySnapshot(jobs: JobActivity[]) {
  ensureDismissedHydrated();
  state = {
    ...state,
    jobs: sortJobs(jobs),
    connected: true,
  };
  emit();
}

export function upsertJobActivity(job: JobActivity) {
  ensureDismissedHydrated();
  const next = state.jobs.filter((item) => item.id !== job.id);
  next.unshift(job);
  state = {
    ...state,
    jobs: sortJobs(next).slice(0, 40),
    connected: true,
  };
  emit();
}

export function dismissFailedJob(jobId: string) {
  ensureDismissedHydrated();
  if (state.dismissedFailures.includes(jobId)) return;
  const dismissedFailures = [...state.dismissedFailures, jobId];
  persistDismissed(dismissedFailures);
  state = { ...state, dismissedFailures };
  emit();
}

export function dismissAllFailedJobs() {
  ensureDismissedHydrated();
  const failedIds = state.jobs.filter((job) => job.status === "error" && !job.stopped).map((job) => job.id);
  const dismissedFailures = Array.from(new Set([...state.dismissedFailures, ...failedIds]));
  persistDismissed(dismissedFailures);
  state = { ...state, dismissedFailures };
  emit();
}

function subscribe(listener: () => void) {
  ensureDismissedHydrated();
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function getSnapshot(): JobActivitySnapshot {
  return state;
}

const SERVER_SNAPSHOT: JobActivitySnapshot = {
  jobs: [],
  dismissedFailures: [],
  connected: false,
};

export function useJobActivityStore(): JobActivitySnapshot {
  return useSyncExternalStore(subscribe, getSnapshot, () => SERVER_SNAPSHOT);
}
