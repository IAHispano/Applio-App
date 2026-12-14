"use client";

import {
  Activity,
  AlertCircle,
  AlertTriangle,
  ArrowRight,
  Bell,
  BookOpen,
  Bug,
  CheckCircle2,
  ChevronDown,
  CircleHelp,
  Globe,
  Heart,
  Info,
  MessageCircle,
  Radio,
  Settings,
  Square,
  X,
} from "lucide-react";
import { usePathname } from "next/navigation";
import { useEffect, useRef, useState } from "react";
import Link from "@/components/layout/IntentLink";
import {
  currentNavigation,
  NAV_SECTIONS,
  resolveRouteContext,
  SETTINGS_ROUTES,
  SETUP_OPTIONAL_ROUTES,
} from "@/components/layout/nav";
import { Badge, Button } from "@/components/ui";
import ProgressBar from "@/components/ui/ProgressBar";
import { stopJob } from "@/lib/api";
import { REMOTE_HOST_ROUTES, useRemoteBridge } from "@/lib/bridge-mode";
import { DOCS_URL, WEBSITE_URL } from "@/lib/ecosystem";
import { useI18n } from "@/lib/i18n";
import { dismissAllFailedJobs, dismissFailedJob, useJobActivityStore } from "@/lib/job-activity-store";
import { jobHref } from "@/lib/job-url";
import {
  clearNotifications,
  dismissNotification,
  markAllNotificationsRead,
  useNotificationsStore,
} from "@/lib/notifications-store";
import { useRealtimeGpuReserved } from "@/lib/realtime-presence";
import { useSetup } from "@/lib/setup";
import { DISCORD_SUPPORT_URL, SUPPORT_URL } from "@/lib/support";
import webPackage from "@/package.json";

const SHORT_LABELS: Record<string, string> = {
  "/inference": "Convert",
  "/realtime": "Realtime",
  "/tts": "TTS",
  "/audio-separator": "Separator",
  "/extra": "Audio Tools",
  "/models": "Voices",
  "/train": "Training",
};

function normalizePct(value?: number): number | null {
  if (typeof value !== "number" || !Number.isFinite(value)) return null;
  const scaled = value > 0 && value <= 1 ? value * 100 : value;
  return Math.max(0, Math.min(100, Math.round(scaled)));
}

export default function TopToolbar() {
  const pathname = usePathname();
  const { t } = useI18n();
  const { remote } = useRemoteBridge();
  const { isReady, loading } = useSetup();
  const { jobs, dismissedFailures } = useJobActivityStore();
  const { items: notifications, unreadCount } = useNotificationsStore();
  const realtimeLive = useRealtimeGpuReserved();
  const [notifOpen, setNotifOpen] = useState(false);
  const [helpOpen, setHelpOpen] = useState(false);
  const [navOpen, setNavOpen] = useState(false);
  const [stoppingIds, setStoppingIds] = useState<Set<string>>(() => new Set());
  const notifRef = useRef<HTMLDivElement>(null);
  const helpRef = useRef<HTMLDivElement>(null);
  const navRef = useRef<HTMLDivElement>(null);

  const context = resolveRouteContext(pathname);
  const settingsActive = SETTINGS_ROUTES.has(pathname);

  const sections = remote
    ? NAV_SECTIONS.map((section) => ({
        ...section,
        items: section.items.filter((item) => !REMOTE_HOST_ROUTES.has(item.to)),
      })).filter((section) => section.items.length)
    : NAV_SECTIONS;

  const activeJobs = jobs.filter((job) => job.status === "running" || job.status === "queued");
  const runningJob = activeJobs.find((job) => job.status === "running") ?? activeJobs[0];
  const unacknowledgedFailures = jobs.filter(
    (job) => job.status === "error" && !job.stopped && !dismissedFailures.includes(job.id),
  );
  const recentJobs = jobs
    .filter((job) => job.status === "done" || (job.status === "error" && job.stopped))
    .slice(0, 6);

  const badgeCount = unreadCount + unacknowledgedFailures.length;
  const hasErrorAttention =
    unacknowledgedFailures.length > 0 || notifications.some((n) => !n.read && n.kind === "error");

  useEffect(() => {
    if (notifOpen) markAllNotificationsRead();
  }, [notifOpen]);

  useEffect(() => {
    if (!notifOpen && !helpOpen && !navOpen) return;
    const onPointerDown = (event: MouseEvent) => {
      const target = event.target as Node | null;
      if (notifOpen && notifRef.current && target && !notifRef.current.contains(target)) {
        setNotifOpen(false);
      }
      if (helpOpen && helpRef.current && target && !helpRef.current.contains(target)) {
        setHelpOpen(false);
      }
      if (navOpen && navRef.current && target && !navRef.current.contains(target)) {
        setNavOpen(false);
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setNotifOpen(false);
        setHelpOpen(false);
        setNavOpen(false);
      }
    };
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [notifOpen, helpOpen, navOpen]);

  // biome-ignore lint/correctness/useExhaustiveDependencies: pathname closes popovers
  useEffect(() => {
    setNotifOpen(false);
    setHelpOpen(false);
    setNavOpen(false);
  }, [pathname]);

  async function handleStop(jobId: string) {
    setStoppingIds((prev) => new Set(prev).add(jobId));
    try {
      await stopJob(jobId);
    } catch {
      /* job panel / history surfaces stop errors */
    } finally {
      setStoppingIds((prev) => {
        const next = new Set(prev);
        next.delete(jobId);
        return next;
      });
    }
  }

  const pct = runningJob?.status === "running" ? normalizePct(runningJob.progress) : null;
  const toggleNotifications = () => {
    setHelpOpen(false);
    setNavOpen(false);
    setNotifOpen((open) => !open);
  };

  const activeNavEntry = sections
    .flatMap((section) => section.items)
    .find((item) => currentNavigation(pathname, item.to));
  const ActiveNavIcon = activeNavEntry?.icon;

  return (
    <div
      role="toolbar"
      className="top-toolbar h-14 shrink-0 border-b border-[var(--border)] bg-[var(--panel)]/95 backdrop-blur-md px-3 sm:px-5 flex items-center justify-between gap-2.5 sm:gap-3 z-30 select-none"
      aria-label={t("Workspace toolbar")}
    >
      {/* Left: Brand Identity + Mobile Workspace Switcher */}
      <div className="flex items-center gap-2 min-w-0 shrink-0">
        <Link
          href="/inference"
          className="inline-flex items-center gap-2 group rounded-lg text-[var(--heading)] shrink-0"
          aria-label={t("Applio - Home")}
        >
          <span
            aria-hidden="true"
            className="block h-5 w-4 shrink-0 bg-[var(--heading)]"
            style={{
              maskImage: "url('/assets/applio-logo.svg')",
              WebkitMaskImage: "url('/assets/applio-logo.svg')",
              maskSize: "contain",
              WebkitMaskSize: "contain",
              maskRepeat: "no-repeat",
              WebkitMaskRepeat: "no-repeat",
              maskPosition: "center",
              WebkitMaskPosition: "center",
            }}
          />
          <span className="hidden lg:inline title text-[16px] tracking-tight text-[var(--heading)] group-hover:opacity-80 transition-opacity">
            Applio
          </span>
        </Link>
        <span className="hidden xl:inline-block text-[10px] font-mono font-medium px-1.5 py-0.5 rounded-md bg-[var(--surface)] text-[var(--muted)] border border-[var(--border)]">
          v{webPackage.version}
        </span>

        {/* Mobile / Tablet Compact Workspace Switcher (replaces floating bottom bar) */}
        <div ref={navRef} className="lg:hidden relative min-w-0">
          <button
            type="button"
            onClick={() => {
              setNotifOpen(false);
              setHelpOpen(false);
              setNavOpen((open) => !open);
            }}
            aria-expanded={navOpen}
            aria-haspopup="menu"
            aria-label={t("Main Navigation")}
            className={`inline-flex items-center gap-1.5 h-8 px-2.5 rounded-lg border text-xs font-medium transition-colors max-w-[190px] ${
              navOpen
                ? "border-[var(--focus-border)] bg-[var(--surface)] text-[var(--heading)]"
                : "border-[var(--border)] bg-[var(--input-bg)] text-[var(--heading)] hover:bg-[var(--surface)]"
            }`}
          >
            {ActiveNavIcon && (
              <ActiveNavIcon size={14} aria-hidden="true" className="text-[var(--accent)] shrink-0" />
            )}
            <span className="truncate">{t(context.label)}</span>
            <ChevronDown
              size={13}
              aria-hidden="true"
              className={`text-[var(--muted)] shrink-0 transition-transform duration-150 ${navOpen ? "rotate-180" : ""}`}
            />
          </button>

          {navOpen && (
            <div
              role="menu"
              aria-label={t("Main Navigation")}
              className="toolbar-popover fixed left-3 right-3 top-[60px] rounded-xl border border-[var(--border)] bg-[var(--panel)] shadow-2xl p-2 z-50 max-h-[calc(100dvh-76px)] overflow-y-auto scrollbar-thin space-y-2.5"
            >
              {sections.map((section, sIdx) => (
                <div key={section.title || `m-sec-${sIdx}`} className="space-y-1">
                  {section.title && (
                    <div className="px-2.5 pt-1 text-[10px] font-semibold uppercase tracking-[0.08em] text-[var(--muted)]/80">
                      {t(section.title)}
                    </div>
                  )}
                  <div className="grid grid-cols-1 sm:grid-cols-2 gap-1">
                    {section.items.map((item) => {
                      const Icon = item.icon;
                      const current = currentNavigation(pathname, item.to);
                      return (
                        <Link
                          key={item.to}
                          role="menuitem"
                          href={item.to}
                          aria-current={current}
                          onNavigate={() => setNavOpen(false)}
                          className={`flex items-center gap-2.5 px-2.5 py-2 rounded-lg text-xs font-medium border transition-colors ${
                            current
                              ? "border-[color-mix(in_srgb,var(--accent)_26%,var(--border))] bg-[var(--surface)] text-[var(--heading)]"
                              : "border-transparent text-[var(--text)] hover:bg-[var(--surface)]/70"
                          }`}
                        >
                          <Icon
                            size={15}
                            aria-hidden="true"
                            className={
                              current ? "text-[var(--accent)] shrink-0" : "text-[var(--muted)] shrink-0"
                            }
                          />
                          <div className="min-w-0 flex-1">
                            <span className="block truncate">{t(item.label)}</span>
                            <span className="block text-[11px] font-normal text-[var(--muted)] truncate">
                              {t(item.blurb)}
                            </span>
                          </div>
                        </Link>
                      );
                    })}
                  </div>
                </div>
              ))}
            </div>
          )}
        </div>
      </div>

      {/* Center: Unified Grouped Studio Navigation (Desktop) */}
      <nav
        aria-label={t("Main Navigation")}
        className="hidden lg:flex items-center gap-1 rounded-xl border border-[var(--border)] bg-[var(--input-bg)] p-1 min-w-0 overflow-x-auto hide-scrollbar"
      >
        {sections.map((section, sIdx) => (
          <div key={section.title || `sec-${sIdx}`} className="flex items-center gap-0.5 shrink-0">
            {sIdx > 0 && <span aria-hidden="true" className="mx-1.5 h-4 w-px bg-[var(--border)] shrink-0" />}
            {section.items.map((item) => {
              const Icon = item.icon;
              const current = currentNavigation(pathname, item.to);
              const itemNeedsSetup = !isReady && !loading && !SETUP_OPTIONAL_ROUTES.has(item.to);
              const shortLabel = SHORT_LABELS[item.to];
              return (
                <Link
                  key={item.to}
                  href={item.to}
                  aria-current={current}
                  title={t(item.label)}
                  className={`relative inline-flex items-center gap-1.5 h-8 px-2.5 xl:px-3 rounded-lg text-[12.5px] font-medium whitespace-nowrap transition-colors duration-150 ${
                    current
                      ? "bg-[var(--surface)] text-[var(--heading)] border border-[color-mix(in_srgb,var(--accent)_24%,var(--border))] shadow-xs"
                      : "text-[var(--muted)] hover:text-[var(--heading)] hover:bg-[var(--surface)]/60 border border-transparent"
                  }`}
                >
                  <Icon
                    size={14}
                    aria-hidden="true"
                    className={current ? "text-[var(--accent)] shrink-0" : "text-[var(--muted)] shrink-0"}
                  />
                  <span className="hidden 2xl:inline">{t(item.label)}</span>
                  <span className="2xl:hidden">{shortLabel ? t(shortLabel) : t(item.label)}</span>
                  {itemNeedsSetup && (
                    <span aria-hidden="true" className="size-1.5 rounded-full bg-amber-400 shrink-0" />
                  )}
                </Link>
              );
            })}
          </div>
        ))}
      </nav>

      {/* Right: Live status pill (when active) + Notifications Bell (sole Job History entry) + Help + Settings */}
      <div className="flex items-center gap-1.5 sm:gap-2 shrink-0">
        {!remote && !isReady && !loading && (
          <Link
            href="/setup"
            className="hidden sm:inline-flex items-center gap-1.5 h-8 px-2.5 rounded-lg bg-amber-500/12 border border-amber-500/30 text-[11.5px] font-medium text-amber-300 hover:bg-amber-500/20 transition-colors"
          >
            <AlertTriangle size={13} aria-hidden="true" className="shrink-0" />
            <span>{t("Complete Setup")}</span>
          </Link>
        )}

        {/* Unified Notifications & Background Activity Button */}
        <div ref={notifRef} className="relative">
          <button
            type="button"
            onClick={toggleNotifications}
            aria-expanded={notifOpen}
            aria-haspopup="dialog"
            aria-label={t("Notifications")}
            title={t("Notifications")}
            className={`toolbar-lcd relative inline-flex items-center justify-center gap-2 h-8 rounded-lg border text-xs transition-colors overflow-hidden ${
              activeJobs.length > 0 || realtimeLive || hasErrorAttention ? "px-2.5" : "w-8 p-0"
            } ${
              notifOpen
                ? "border-[var(--focus-border)] bg-[var(--surface)] text-[var(--heading)]"
                : hasErrorAttention && activeJobs.length === 0 && !realtimeLive
                  ? "border-[color-mix(in_srgb,var(--err)_35%,transparent)] bg-[color-mix(in_srgb,var(--err)_8%,transparent)] text-[var(--err)] hover:bg-[color-mix(in_srgb,var(--err)_14%,transparent)]"
                  : activeJobs.length > 0 || realtimeLive
                    ? "border-[var(--focus-border)] bg-[var(--input-bg)] text-[var(--heading)] hover:bg-[var(--surface)]"
                    : "border-transparent bg-transparent text-[var(--muted)] hover:text-[var(--heading)] hover:bg-[var(--surface)]"
            }`}
          >
            <span className="relative inline-flex items-center justify-center shrink-0">
              <Bell size={15} aria-hidden="true" />
              {activeJobs.length > 0 || realtimeLive ? (
                <span
                  aria-hidden="true"
                  className="absolute -top-0.5 -right-0.5 size-2 rounded-full bg-[var(--ok)] ring-2 ring-[var(--panel)] animate-pulse"
                />
              ) : hasErrorAttention ? (
                <span
                  aria-hidden="true"
                  className="absolute -top-0.5 -right-0.5 size-2 rounded-full bg-[var(--err)] ring-2 ring-[var(--panel)]"
                />
              ) : badgeCount > 0 ? (
                <span
                  aria-hidden="true"
                  className="absolute -top-1 -right-1 min-w-[14px] h-[14px] px-1 rounded-full bg-[var(--accent)] text-[var(--cta-text)] text-[9px] font-bold tabular-nums flex items-center justify-center leading-none"
                >
                  {badgeCount > 9 ? "9+" : badgeCount}
                </span>
              ) : null}
            </span>

            {activeJobs.length > 0 ? (
              <span className="hidden sm:inline font-medium text-[var(--heading)] tabular-nums whitespace-nowrap">
                {t("{count} running", { count: activeJobs.length })}
              </span>
            ) : realtimeLive ? (
              <span className="hidden sm:inline font-medium text-[var(--heading)] whitespace-nowrap">
                {t("Realtime streaming")}
              </span>
            ) : hasErrorAttention && unacknowledgedFailures.length > 0 ? (
              <span className="hidden sm:inline font-medium text-[var(--err)] tabular-nums whitespace-nowrap">
                {t("{count} failed", { count: unacknowledgedFailures.length })}
              </span>
            ) : null}

            {activeJobs.length > 0 && runningJob && (
              <span
                aria-hidden="true"
                className="absolute left-0 right-0 bottom-0 h-[2px] bg-[var(--border)]"
              >
                <span
                  className="block h-full bg-[var(--ok)] transition-[width] duration-300"
                  style={{ width: `${pct ?? 35}%` }}
                />
              </span>
            )}
          </button>

          {notifOpen && (
            <div
              role="dialog"
              aria-label={t("Notifications")}
              className="toolbar-popover absolute right-0 top-[calc(100%+8px)] w-[min(380px,calc(100vw-1.5rem))] rounded-xl border border-[var(--border)] bg-[var(--panel)] shadow-2xl overflow-hidden z-50 flex flex-col"
            >
              {/* Popover Header */}
              <div className="px-3.5 py-2.5 border-b border-[var(--border)] flex items-center justify-between gap-2 shrink-0">
                <div className="flex items-center gap-2 min-w-0">
                  <Bell size={14} className="text-[var(--muted)] shrink-0" aria-hidden="true" />
                  <span className="text-xs font-semibold text-[var(--heading)] truncate">
                    {t("Notifications")}
                  </span>
                  {activeJobs.length > 0 && <Badge variant="info">{activeJobs.length}</Badge>}
                </div>
                {notifications.length > 0 && (
                  <button
                    type="button"
                    onClick={clearNotifications}
                    className="text-[11px] font-medium text-[var(--muted)] hover:text-[var(--heading)] bg-transparent border-0 p-0"
                  >
                    {t("Clear")}
                  </button>
                )}
              </div>

              {/* Scrollable Feed: Active Jobs + App Notifications + Recent Jobs */}
              <div className="max-h-[420px] overflow-y-auto scrollbar-thin divide-y divide-[var(--border)]">
                {realtimeLive && (
                  <div className="p-3 flex items-center justify-between gap-3 bg-[color-mix(in_srgb,var(--ok)_5%,transparent)]">
                    <div className="flex items-center gap-2.5 min-w-0">
                      <Radio size={15} className="text-[var(--ok)] shrink-0" aria-hidden="true" />
                      <div className="min-w-0">
                        <p className="text-xs font-semibold text-[var(--heading)] m-0 truncate">
                          {t("Realtime streaming")}
                        </p>
                        <p className="text-[11px] text-[var(--muted)] m-0 truncate">
                          {t("GPU reserved while live")}
                        </p>
                      </div>
                    </div>
                    <Button
                      href="/realtime"
                      variant="ghost"
                      className="app-button-compact shrink-0"
                      onClick={() => setNotifOpen(false)}
                    >
                      {t("Open")}
                    </Button>
                  </div>
                )}

                {activeJobs.length > 0 && (
                  <div className="p-3 space-y-2.5">
                    {activeJobs.map((job) => {
                      const jobPct = job.status === "running" ? normalizePct(job.progress) : null;
                      return (
                        <div
                          key={job.id}
                          className="rounded-lg border border-[var(--border)] bg-[var(--input-bg)] p-2.5 space-y-2"
                        >
                          <div className="flex items-start justify-between gap-2">
                            <Link
                              href={jobHref(job.id)}
                              onNavigate={() => setNotifOpen(false)}
                              className="min-w-0 flex-1 group"
                            >
                              <p className="text-xs font-semibold text-[var(--heading)] group-hover:underline truncate m-0">
                                {t(job.label)}
                              </p>
                              <p className="text-[11px] text-[var(--muted)] truncate m-0 mt-0.5">
                                {job.stage
                                  ? t(job.stage)
                                  : job.status === "queued"
                                    ? t("Queued")
                                    : t("Running")}
                              </p>
                            </Link>
                            <div className="flex items-center gap-1.5 shrink-0">
                              {jobPct !== null && (
                                <span className="text-[11px] font-mono tabular-nums text-[var(--muted)]">
                                  {jobPct}%
                                </span>
                              )}
                              <button
                                type="button"
                                disabled={stoppingIds.has(job.id)}
                                onClick={() => void handleStop(job.id)}
                                title={t("Cancel")}
                                aria-label={`${t("Cancel")} ${t(job.label)}`}
                                className="inline-flex items-center justify-center size-7 p-0 rounded-md border border-[var(--border)] bg-transparent text-[var(--muted)] hover:text-[var(--err)] hover:border-[color-mix(in_srgb,var(--err)_40%,transparent)]"
                              >
                                <Square size={11} aria-hidden="true" />
                              </button>
                            </div>
                          </div>
                          <ProgressBar progress={jobPct} showValue={false} />
                        </div>
                      );
                    })}
                  </div>
                )}

                {unacknowledgedFailures.length > 0 && (
                  <div className="p-3 space-y-2">
                    <div className="flex items-center justify-between gap-2">
                      <span className="text-[11px] font-semibold uppercase tracking-wider text-[var(--err)]">
                        {t("Failed")}
                      </span>
                      {unacknowledgedFailures.length > 1 && (
                        <button
                          type="button"
                          onClick={dismissAllFailedJobs}
                          className="text-[11px] text-[var(--muted)] hover:text-[var(--heading)] bg-transparent border-0 p-0"
                        >
                          {t("Dismiss all")}
                        </button>
                      )}
                    </div>
                    {unacknowledgedFailures.map((job) => (
                      <div
                        key={job.id}
                        className="rounded-lg border border-[color-mix(in_srgb,var(--err)_30%,transparent)] bg-[color-mix(in_srgb,var(--err)_6%,var(--input-bg))] p-2.5 flex items-start justify-between gap-2"
                      >
                        <Link
                          href={jobHref(job.id)}
                          onNavigate={() => {
                            dismissFailedJob(job.id);
                            setNotifOpen(false);
                          }}
                          className="min-w-0 flex-1"
                        >
                          <p className="text-xs font-semibold text-[var(--heading)] truncate m-0">
                            {t(job.label)}
                          </p>
                          <p className="text-[11px] text-[var(--err)] line-clamp-2 m-0 mt-0.5">
                            {job.error || t("Failed. Open the job for details.")}
                          </p>
                        </Link>
                        <button
                          type="button"
                          onClick={() => dismissFailedJob(job.id)}
                          aria-label={t("Dismiss")}
                          title={t("Dismiss")}
                          className="inline-flex items-center justify-center size-6 p-0 rounded-md border-0 bg-transparent text-[var(--muted)] hover:text-[var(--heading)] shrink-0"
                        >
                          <X size={13} aria-hidden="true" />
                        </button>
                      </div>
                    ))}
                  </div>
                )}

                {notifications.length > 0 && (
                  <div className="p-2.5 space-y-1.5">
                    {notifications.slice(0, 8).map((item) => {
                      const isErr = item.kind === "error";
                      const Icon = isErr ? AlertCircle : item.kind === "success" ? CheckCircle2 : Info;
                      return (
                        <div
                          key={item.id}
                          className="rounded-lg border border-[var(--border)] bg-[var(--input-bg)] px-2.5 py-2 flex items-start gap-2.5"
                        >
                          <Icon
                            size={14}
                            aria-hidden="true"
                            className={`shrink-0 mt-0.5 ${
                              isErr
                                ? "text-[var(--err)]"
                                : item.kind === "success"
                                  ? "text-[var(--ok)]"
                                  : "text-[var(--muted)]"
                            }`}
                          />
                          <div className="min-w-0 flex-1 space-y-1">
                            {item.title && (
                              <p className="text-xs font-semibold text-[var(--heading)] truncate m-0">
                                {item.title}
                              </p>
                            )}
                            <p className="text-[11px] text-[var(--muted)] m-0 leading-snug break-words">
                              {item.text}
                            </p>
                            {item.action && (
                              <div className="pt-0.5">
                                <Button
                                  variant="ghost"
                                  className="app-button-compact"
                                  href={item.action.href}
                                  target={
                                    item.action.href && !item.action.href.startsWith("/")
                                      ? "_blank"
                                      : undefined
                                  }
                                  onClick={() => {
                                    item.action?.onClick?.();
                                    setNotifOpen(false);
                                  }}
                                >
                                  {item.action.label}
                                </Button>
                              </div>
                            )}
                          </div>
                          <button
                            type="button"
                            onClick={() => dismissNotification(item.id)}
                            aria-label={t("Dismiss")}
                            className="inline-flex items-center justify-center size-6 p-0 rounded-md border-0 bg-transparent text-[var(--muted)] hover:text-[var(--heading)] shrink-0"
                          >
                            <X size={12} aria-hidden="true" />
                          </button>
                        </div>
                      );
                    })}
                  </div>
                )}

                {recentJobs.length > 0 && (
                  <div className="p-2">
                    <div className="px-2 py-1 text-[10.5px] font-semibold uppercase tracking-wider text-[var(--muted)]">
                      {t("Recent activity")}
                    </div>
                    <ul className="list-none m-0 p-0 space-y-0.5">
                      {recentJobs.map((job) => (
                        <li key={job.id}>
                          <Link
                            href={jobHref(job.id)}
                            onNavigate={() => setNotifOpen(false)}
                            className="flex items-center justify-between gap-2 px-2 py-1.5 rounded-lg hover:bg-[var(--surface)] transition-colors"
                          >
                            <span className="flex items-center gap-2 min-w-0">
                              <CheckCircle2
                                size={13}
                                aria-hidden="true"
                                className={
                                  job.stopped ? "text-[var(--muted)] shrink-0" : "text-[var(--ok)] shrink-0"
                                }
                              />
                              <span className="text-xs text-[var(--text)] truncate">{t(job.label)}</span>
                            </span>
                            <span className="text-[11px] text-[var(--muted)] shrink-0">
                              {job.stopped ? t("Stopped") : t("Completed")}
                            </span>
                          </Link>
                        </li>
                      ))}
                    </ul>
                  </div>
                )}

                {!realtimeLive &&
                  activeJobs.length === 0 &&
                  unacknowledgedFailures.length === 0 &&
                  notifications.length === 0 &&
                  recentJobs.length === 0 && (
                    <div className="px-4 py-6 text-center space-y-1">
                      <p className="text-xs font-medium text-[var(--heading)] m-0">{t("No active jobs")}</p>
                      <p className="text-[11px] text-[var(--muted)] m-0">
                        {t("Conversions, separations, and training jobs will appear here.")}
                      </p>
                    </div>
                  )}
              </div>

              {/* Sole entry point to the full Job History */}
              <div className="p-2 border-t border-[var(--border)] bg-[var(--input-bg)]/70 shrink-0">
                <Button
                  href="/jobs"
                  variant="ghost"
                  block
                  className="app-button-compact"
                  iconAfter={<ArrowRight size={13} />}
                  onClick={() => setNotifOpen(false)}
                >
                  {t("Job history")}
                </Button>
              </div>
            </div>
          )}
        </div>

        {/* Help Popover */}
        <div ref={helpRef} className="relative">
          <button
            type="button"
            onClick={() => {
              setNotifOpen(false);
              setNavOpen(false);
              setHelpOpen((open) => !open);
            }}
            aria-expanded={helpOpen}
            aria-haspopup="menu"
            aria-label={t("Help")}
            title={t("Help")}
            className={`inline-flex items-center justify-center size-8 p-0 rounded-lg border transition-colors ${
              helpOpen
                ? "border-[var(--focus-border)] bg-[var(--surface)] text-[var(--heading)]"
                : "border-transparent bg-transparent text-[var(--muted)] hover:text-[var(--heading)] hover:bg-[var(--surface)]"
            }`}
          >
            <CircleHelp size={16} aria-hidden="true" />
          </button>

          {helpOpen && (
            <div
              role="menu"
              aria-label={t("Help")}
              className="toolbar-popover absolute right-0 top-[calc(100%+8px)] w-56 rounded-xl border border-[var(--border)] bg-[var(--panel)] shadow-2xl p-1.5 z-50 space-y-0.5"
            >
              <a
                role="menuitem"
                href={DOCS_URL}
                target="_blank"
                rel="noopener noreferrer"
                onClick={() => setHelpOpen(false)}
                className="flex items-center gap-2.5 px-2.5 py-2 rounded-lg text-xs text-[var(--text)] hover:bg-[var(--surface)]"
              >
                <BookOpen size={14} className="text-[var(--muted)] shrink-0" aria-hidden="true" />
                <span>{t("Documentation")}</span>
              </a>
              <a
                role="menuitem"
                href={DISCORD_SUPPORT_URL}
                target="_blank"
                rel="noopener noreferrer"
                onClick={() => setHelpOpen(false)}
                className="flex items-center gap-2.5 px-2.5 py-2 rounded-lg text-xs text-[var(--text)] hover:bg-[var(--surface)]"
              >
                <MessageCircle size={14} className="text-[var(--muted)] shrink-0" aria-hidden="true" />
                <span>{t("Discord support")}</span>
              </a>
              {!remote && (
                <>
                  <Link
                    role="menuitem"
                    href="/report"
                    onNavigate={() => setHelpOpen(false)}
                    className="flex items-center gap-2.5 px-2.5 py-2 rounded-lg text-xs text-[var(--text)] hover:bg-[var(--surface)]"
                  >
                    <Bug size={14} className="text-[var(--muted)] shrink-0" aria-hidden="true" />
                    <span>{t("Report a Bug")}</span>
                  </Link>
                  <Link
                    role="menuitem"
                    href="/?overview=1"
                    onNavigate={() => setHelpOpen(false)}
                    className="flex items-center gap-2.5 px-2.5 py-2 rounded-lg text-xs text-[var(--text)] hover:bg-[var(--surface)]"
                  >
                    <Activity size={14} className="text-[var(--muted)] shrink-0" aria-hidden="true" />
                    <span>{t("System Diagnostics")}</span>
                  </Link>
                </>
              )}
              <div className="my-1 border-t border-[var(--border)]" />
              <a
                role="menuitem"
                href={WEBSITE_URL}
                target="_blank"
                rel="noopener noreferrer"
                onClick={() => setHelpOpen(false)}
                className="flex items-center gap-2.5 px-2.5 py-2 rounded-lg text-xs text-[var(--muted)] hover:text-[var(--heading)] hover:bg-[var(--surface)]"
              >
                <Globe size={14} className="shrink-0" aria-hidden="true" />
                <span>{t("Website")}</span>
              </a>
              <a
                role="menuitem"
                href={SUPPORT_URL}
                target="_blank"
                rel="noopener noreferrer"
                onClick={() => setHelpOpen(false)}
                className="flex items-center gap-2.5 px-2.5 py-2 rounded-lg text-xs text-[var(--muted)] hover:text-[var(--heading)] hover:bg-[var(--surface)]"
              >
                <Heart size={14} className="shrink-0" aria-hidden="true" />
                <span>{t("Support us")}</span>
              </a>
            </div>
          )}
        </div>

        {/* Settings quick button */}
        {!remote && (
          <Link
            href="/settings"
            aria-label={t("Settings")}
            title={t("Settings")}
            aria-current={settingsActive ? "page" : undefined}
            className={`inline-flex items-center justify-center size-8 rounded-lg border transition-colors ${
              settingsActive
                ? "border-[var(--focus-border)] bg-[var(--accent-soft)] text-[var(--accent)]"
                : "border-transparent text-[var(--muted)] hover:text-[var(--heading)] hover:bg-[var(--surface)]"
            }`}
          >
            <Settings size={16} aria-hidden="true" />
          </Link>
        )}
      </div>
    </div>
  );
}
