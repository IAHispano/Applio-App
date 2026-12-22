"use client";

import {
  Activity,
  AlertTriangle,
  ArrowRight,
  BookOpen,
  Bug,
  Heart,
  History,
  MessageCircle,
  Radio,
  Settings,
} from "lucide-react";
import { usePathname } from "next/navigation";
import { useEffect, useRef } from "react";
import Link from "@/components/layout/IntentLink";
import {
  currentNavigation,
  NAV_SECTIONS,
  SETTINGS_ROUTES,
  SETUP_OPTIONAL_ROUTES,
} from "@/components/layout/nav";
import ProgressBar from "@/components/ui/ProgressBar";
import { REMOTE_HOST_ROUTES, useRemoteBridge } from "@/lib/bridge-mode";
import { DOCS_URL } from "@/lib/ecosystem";
import { useI18n } from "@/lib/i18n";
import { useJobActivityStore } from "@/lib/job-activity-store";
import { jobHref } from "@/lib/job-url";
import { useRealtimeGpuReserved } from "@/lib/realtime-presence";
import { useSetup } from "@/lib/setup";
import { DISCORD_SUPPORT_URL, SUPPORT_URL } from "@/lib/support";
import webPackage from "@/package.json";

function normalizePct(value?: number): number | null {
  if (typeof value !== "number" || !Number.isFinite(value)) return null;
  const scaled = value > 0 && value <= 1 ? value * 100 : value;
  return Math.max(0, Math.min(100, Math.round(scaled)));
}

export function SidebarNavContent({ onNavigate }: { onNavigate?: () => void }) {
  const pathname = usePathname();
  const { t } = useI18n();
  const { isReady, loading } = useSetup();
  const { remote } = useRemoteBridge();
  const { jobs, dismissedFailures } = useJobActivityStore();
  const realtimeLive = useRealtimeGpuReserved();
  const navigation = useRef<HTMLElement>(null);

  // biome-ignore lint/correctness/useExhaustiveDependencies: a route change updates aria-current
  useEffect(() => {
    const nav = navigation.current;
    if (!nav?.clientHeight || nav.scrollHeight <= nav.clientHeight) return;
    const current = nav.querySelector("[aria-current]");
    if (!current) return;
    const navTop = nav.getBoundingClientRect().top;
    const navBottom = navTop + nav.clientHeight;
    const item = current.getBoundingClientRect();
    if (item.top < navTop) nav.scrollTop -= navTop - item.top;
    else if (item.bottom > navBottom) nav.scrollTop += item.bottom - navBottom;
  }, [pathname]);

  const sections = remote
    ? NAV_SECTIONS.map((section) => ({
        ...section,
        items: section.items.filter((item) => !REMOTE_HOST_ROUTES.has(item.to)),
      })).filter((section) => section.items.length)
    : NAV_SECTIONS;

  const activeJobs = jobs.filter((job) => job.status === "running" || job.status === "queued");
  const runningJob = activeJobs.find((job) => job.status === "running") ?? activeJobs[0];
  const failedJobs = jobs.filter(
    (job) => job.status === "error" && !job.stopped && !dismissedFailures.includes(job.id),
  );
  const pct = runningJob?.status === "running" ? normalizePct(runningJob.progress) : null;

  const jobsCurrent = currentNavigation(pathname, "/jobs");
  const settingsCurrent = SETTINGS_ROUTES.has(pathname) ? "page" : undefined;
  const reportCurrent = pathname === "/report" ? "page" : undefined;
  const diagCurrent = pathname === "/" ? "page" : undefined;

  return (
    <>
      {/* Brand Header */}
      <div className="h-14 px-4 flex items-center justify-between shrink-0 border-b border-[var(--border)] bg-[var(--surface)]/35">
        <Link
          href="/inference"
          onNavigate={onNavigate}
          className="flex items-center gap-2.5 group rounded-lg min-w-0"
          aria-label={t("Applio - Home")}
        >
          <span
            aria-hidden="true"
            className="h-5 w-4 shrink-0 bg-[var(--heading)]"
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
          <span className="title text-[17px] tracking-tight text-[var(--heading)] group-hover:opacity-80 transition-opacity">
            Applio
          </span>
        </Link>
        <span className="text-[10px] font-mono font-medium px-1.5 py-0.5 rounded-md bg-[var(--input-bg)] text-[var(--muted)] border border-[var(--border)]">
          v{webPackage.version}
        </span>
      </div>

      {/* Setup Incomplete Notice */}
      {!remote && !isReady && !loading && (
        <div className="mx-3 mt-3 p-2.5 rounded-xl bg-amber-500/10 border border-amber-500/25 text-xs">
          <div className="flex items-center gap-1.5 font-semibold text-amber-400">
            <AlertTriangle size={13} className="shrink-0" />
            <span>{t("Setup Required")}</span>
          </div>
          <p className="text-[11px] text-amber-200/80 mt-1 m-0 leading-snug">
            {t("Core engine dependencies are incomplete.")}
          </p>
          <Link
            href="/setup"
            onNavigate={onNavigate}
            className="mt-2 inline-flex items-center gap-1 text-[11px] font-medium text-amber-300 hover:text-amber-200 transition-colors"
          >
            <span>{t("Complete Setup")}</span>
            <ArrowRight size={11} />
          </Link>
        </div>
      )}

      {/* Main Navigation Groups + Resources */}
      <nav
        ref={navigation}
        className="flex flex-col gap-4 px-3 py-3.5 lg:flex-1 lg:min-h-0 lg:overflow-y-auto scrollbar-thin"
        aria-label={t("Main Navigation")}
      >
        {sections.map((section, sIdx) => (
          <div
            key={section.title || `sec-${sIdx}`}
            className={sIdx > 0 ? "pt-3 border-t border-[var(--border)]/60 space-y-1" : "space-y-1"}
          >
            {section.title && (
              <h2 className="px-2.5 pb-1 text-[10px] font-semibold uppercase tracking-[0.09em] text-[var(--muted)]/75 select-none m-0">
                {t(section.title)}
              </h2>
            )}
            <ul className="space-y-0.5 list-none m-0 p-0">
              {section.items.map((item) => {
                const Icon = item.icon;
                const current = currentNavigation(pathname, item.to);
                const itemNeedsSetup = !isReady && !loading && !SETUP_OPTIONAL_ROUTES.has(item.to);
                const isLiveRealtime = item.to === "/realtime" && realtimeLive;

                return (
                  <li key={item.to}>
                    <Link
                      href={item.to}
                      onNavigate={onNavigate}
                      aria-current={current}
                      className={`nav-press flex items-center gap-2.5 px-2.5 py-2 lg:py-1.5 rounded-lg text-[13px] border transition-colors duration-150 relative min-h-[40px] lg:min-h-[35px] ${
                        current
                          ? "bg-[var(--surface)] border-[color-mix(in_srgb,var(--accent)_24%,var(--border))] text-[var(--heading)] font-semibold shadow-xs"
                          : "border-transparent text-[var(--muted)] hover:text-[var(--heading)] hover:bg-[var(--surface)]/70"
                      }`}
                    >
                      {current && (
                        <span
                          key={item.to}
                          className="nav-pill absolute left-0.5 w-[3px] h-4 bg-[var(--accent)] rounded-full"
                          aria-hidden="true"
                        />
                      )}
                      <Icon
                        aria-hidden="true"
                        className={`w-4 h-4 shrink-0 transition-colors ${
                          current ? "text-[var(--accent)]" : "text-[var(--muted)]"
                        }`}
                      />
                      <span className="min-w-0 truncate">{t(item.label)}</span>
                      {isLiveRealtime ? (
                        <span
                          aria-hidden="true"
                          className="ml-auto size-2 rounded-full bg-[var(--ok)] animate-pulse shrink-0"
                        />
                      ) : item.badge ? (
                        <span className="ml-auto text-[10px] px-1.5 py-0.5 rounded bg-[var(--accent-soft)] text-[var(--muted)] font-medium border border-[var(--border)]">
                          {t(item.badge)}
                        </span>
                      ) : itemNeedsSetup ? (
                        <span className="ml-auto text-[9px] px-1.5 py-0.5 rounded bg-amber-500/10 text-amber-400 font-medium border border-amber-500/20">
                          {t("Setup")}
                        </span>
                      ) : null}
                    </Link>
                  </li>
                );
              })}
            </ul>
          </div>
        ))}

        {/* Help & Resources */}
        <div className="mt-auto pt-3 border-t border-[var(--border)]/60 space-y-1.5">
          <h2 className="px-2 pb-0.5 text-[10px] font-semibold uppercase tracking-[0.09em] text-[var(--muted)]/75 select-none m-0">
            {t("Help")}
          </h2>
          <ul className="grid grid-cols-2 gap-1 list-none m-0 p-0">
            <li>
              <a
                href={DOCS_URL}
                target="_blank"
                rel="noopener noreferrer"
                onClick={onNavigate}
                title={t("Documentation")}
                className="flex items-center gap-1.5 px-2 py-1.5 rounded-lg text-[11.5px] text-[var(--muted)] hover:text-[var(--heading)] hover:bg-[var(--surface)]/70 transition-colors min-h-[30px] min-w-0"
              >
                <BookOpen size={13} aria-hidden="true" className="shrink-0" />
                <span className="truncate">{t("Documentation")}</span>
              </a>
            </li>
            <li>
              <a
                href={DISCORD_SUPPORT_URL}
                target="_blank"
                rel="noopener noreferrer"
                onClick={onNavigate}
                title={t("Discord support")}
                className="flex items-center gap-1.5 px-2 py-1.5 rounded-lg text-[11.5px] text-[var(--muted)] hover:text-[var(--heading)] hover:bg-[var(--surface)]/70 transition-colors min-h-[30px] min-w-0"
              >
                <MessageCircle size={13} aria-hidden="true" className="shrink-0" />
                <span className="truncate">{t("Discord support")}</span>
              </a>
            </li>
            {!remote && (
              <>
                <li>
                  <Link
                    href="/report"
                    onNavigate={onNavigate}
                    aria-current={reportCurrent}
                    title={t("Report a Bug")}
                    className={`flex items-center gap-1.5 px-2 py-1.5 rounded-lg text-[11.5px] transition-colors min-h-[30px] min-w-0 ${
                      reportCurrent
                        ? "bg-[var(--surface)] text-[var(--heading)] font-medium"
                        : "text-[var(--muted)] hover:text-[var(--heading)] hover:bg-[var(--surface)]/70"
                    }`}
                  >
                    <Bug size={13} aria-hidden="true" className="shrink-0" />
                    <span className="truncate">{t("Report a Bug")}</span>
                  </Link>
                </li>
                <li>
                  <Link
                    href="/?overview=1"
                    onNavigate={onNavigate}
                    aria-current={diagCurrent}
                    title={t("System Diagnostics")}
                    className={`flex items-center gap-1.5 px-2 py-1.5 rounded-lg text-[11.5px] transition-colors min-h-[30px] min-w-0 ${
                      diagCurrent
                        ? "bg-[var(--surface)] text-[var(--heading)] font-medium"
                        : "text-[var(--muted)] hover:text-[var(--heading)] hover:bg-[var(--surface)]/70"
                    }`}
                  >
                    <Activity size={13} aria-hidden="true" className="shrink-0" />
                    <span className="truncate">{t("System Diagnostics")}</span>
                  </Link>
                </li>
              </>
            )}
            <li className="col-span-2">
              <a
                href={SUPPORT_URL}
                target="_blank"
                rel="noopener noreferrer"
                onClick={onNavigate}
                title={t("Support us")}
                className="flex items-center justify-center gap-1.5 px-2 py-1.5 rounded-lg text-[11.5px] text-[var(--muted)] hover:text-[var(--heading)] hover:bg-[var(--surface)]/70 transition-colors min-h-[30px] min-w-0"
              >
                <Heart size={13} aria-hidden="true" className="shrink-0" />
                <span className="truncate">{t("Support us")}</span>
              </a>
            </li>
          </ul>
        </div>
      </nav>

      {/* Live Job / Realtime Status Card (when active) */}
      {(runningJob || realtimeLive) && (
        <div className="shrink-0 mx-3 mb-2.5 rounded-xl border border-[var(--border)] bg-[var(--input-bg)] p-2.5 space-y-1.5">
          {runningJob ? (
            <Link href={jobHref(runningJob.id)} onNavigate={onNavigate} className="block group space-y-1.5">
              <div className="flex items-center justify-between gap-2 text-[11.5px]">
                <span className="font-medium text-[var(--heading)] group-hover:underline truncate">
                  {t(runningJob.label)}
                </span>
                {pct !== null && (
                  <span className="font-mono tabular-nums text-[10.5px] text-[var(--muted)] shrink-0">
                    {pct}%
                  </span>
                )}
              </div>
              <ProgressBar progress={pct} showValue={false} />
            </Link>
          ) : (
            <Link
              href="/realtime"
              onNavigate={onNavigate}
              className="flex items-center gap-2 text-[11.5px] text-[var(--heading)]"
            >
              <Radio size={13} aria-hidden="true" className="text-[var(--ok)] shrink-0" />
              <span className="truncate font-medium">{t("Realtime streaming")}</span>
            </Link>
          )}
        </div>
      )}

      {/* Docked Footer: Icon-only History & Settings */}
      <div className="shrink-0 p-2 border-t border-[var(--border)] bg-[var(--input-bg)]/60 flex items-center gap-1.5">
        <Link
          href="/jobs"
          onNavigate={onNavigate}
          aria-current={jobsCurrent}
          aria-label={t("Job history")}
          title={
            activeJobs.length > 0
              ? `${t("Job history")} — ${t("{count} running", { count: activeJobs.length })}`
              : failedJobs.length > 0
                ? `${t("Job history")} — ${t("{count} failed", { count: failedJobs.length })}`
                : t("Job history")
          }
          className={`nav-press relative flex-1 inline-flex items-center justify-center h-9 rounded-lg border transition-colors ${
            jobsCurrent
              ? "border-[color-mix(in_srgb,var(--accent)_24%,var(--border))] bg-[var(--surface)] text-[var(--accent)] shadow-xs"
              : "border-transparent text-[var(--muted)] hover:text-[var(--heading)] hover:bg-[var(--surface)]"
          }`}
        >
          <span className="relative inline-flex items-center justify-center shrink-0">
            <History size={16} aria-hidden="true" />
            {activeJobs.length > 0 ? (
              <span
                aria-hidden="true"
                className="absolute -top-0.5 -right-0.5 size-2 rounded-full bg-[var(--ok)] ring-2 ring-[var(--panel)] animate-pulse"
              />
            ) : failedJobs.length > 0 ? (
              <span
                aria-hidden="true"
                className="absolute -top-0.5 -right-0.5 size-2 rounded-full bg-[var(--err)] ring-2 ring-[var(--panel)]"
              />
            ) : null}
          </span>
        </Link>
        {!remote && (
          <Link
            href="/settings"
            onNavigate={onNavigate}
            aria-current={settingsCurrent}
            aria-label={t("Settings")}
            title={t("Settings")}
            className={`nav-press flex-1 inline-flex items-center justify-center h-9 rounded-lg border transition-colors ${
              settingsCurrent
                ? "border-[color-mix(in_srgb,var(--accent)_24%,var(--border))] bg-[var(--surface)] text-[var(--accent)] shadow-xs"
                : "border-transparent text-[var(--muted)] hover:text-[var(--heading)] hover:bg-[var(--surface)]"
            }`}
          >
            <Settings size={16} aria-hidden="true" />
          </Link>
        )}
      </div>
    </>
  );
}

export default function Sidebar() {
  const { t } = useI18n();
  return (
    <aside
      className="hidden lg:flex flex-col w-[var(--sidebar-w)] shrink-0 bg-[var(--panel)] border border-[var(--border)] text-[var(--text)] ml-[var(--sidebar-gap)] mr-0 my-3 rounded-2xl shadow-lg overflow-hidden select-none min-h-0 transition-colors duration-200"
      aria-label={t("Sidebar Navigation")}
    >
      <SidebarNavContent />
    </aside>
  );
}
