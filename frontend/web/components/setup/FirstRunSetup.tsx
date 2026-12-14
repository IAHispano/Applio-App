"use client";

import { ArrowRight, Check, CheckCircle2, Copy, RefreshCw, Terminal, XCircle } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { JobStage } from "@/components/JobStatus";
import SetupAmbientDots from "@/components/setup/SetupAmbientDots";
import SetupLogLine from "@/components/setup/SetupLogLine";
import {
  acceptTerms,
  TermsAgreementBody,
  useAcceptedTerms,
  usePrivacyGuide,
} from "@/components/setup/TermsModal";
import { Alert, Badge, Button, Card, CardHeader, Disclosure } from "@/components/ui";
import ProgressBar from "@/components/ui/ProgressBar";
import { apiSend, errMsg, type Job, pollJob } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { waitForApiGeneration } from "@/lib/settings-actions";
import { useSetup } from "@/lib/setup";
import { isHiddenSetupLine, mergeSetupLines } from "@/lib/setup-logs";
import { toast } from "@/lib/toast";
import { cleanJobLogs } from "@/lib/useJob";

interface FirstRunSetupProps {
  onComplete: () => void;
}

function setupBridge() {
  return (window as unknown as { applio?: { restartAfterSetup?: (jobId: string) => Promise<void> } }).applio;
}

// Setup phases reported through the job's structured `stage` field (see the
// `jobs.stage(...)` calls in backend/rust-api/src/setup/setup_install.rs).
// A later phase implies every earlier one finished.
const SETUP_PHASES: Record<string, number> = {
  "Creating Python environment…": 1,
  "Installing dependencies…": 2,
  "Downloading models…": 3,
  "Verifying installation…": 4,
};
// The installer only reports success after every readiness check passes, so a
// done job means the whole checklist is complete.
const DONE_PHASE = 5;

// Phase estimation from console output, used when a job has no stage value
// (for example one restored from history). Matches what the installer logs.
function phaseFromLogs(text: string): number {
  if (/verifying installation|web interface ready|default training pretrains/i.test(text)) {
    return 4;
  }
  if (/downloading all files|retrying download|prerequisites installed/i.test(text)) {
    return 3;
  }
  if (
    /torch installation policy|installing microsoft visual c|native amd rocm|removing amd rocm/i.test(text)
  ) {
    return 2;
  }
  if (/creating virtual environment|using cpython|app venv/i.test(text)) {
    return 1;
  }
  return 0;
}

export default function FirstRunSetup({ onComplete }: FirstRunSetupProps) {
  const { t } = useI18n();
  const termsAccepted = useAcceptedTerms();
  const privacyGuide = usePrivacyGuide();
  const { refresh: refreshSetup } = useSetup();
  const [jobId, setJobId] = useState<string | null>(null);
  const [job, setJob] = useState<Job | null>(null);
  const [error, setError] = useState("");
  const [copied, setCopied] = useState(false);
  const [countdown, setCountdown] = useState<number | null>(null);
  const [desktop, setDesktop] = useState(false);
  const [restarting, setRestarting] = useState(false);
  const completionStarted = useRef(false);
  const launchRequest = useRef<AbortController | null>(null);
  const installedInstance = job?.result?.instanceId;

  const autoStartedRef = useRef(false);
  const logsRef = useRef<HTMLDivElement | null>(null);
  const [logsOpen, setLogsOpen] = useState(false);
  // Furthest setup phase reached so far. Kept monotonic so the checklist never
  // flaps backwards when early log lines scroll out of the capped history.
  const setupPhase = useRef(0);

  // Auto-start installation on mount
  useEffect(() => {
    if (!termsAccepted || autoStartedRef.current) return;
    autoStartedRef.current = true;
    setDesktop(typeof setupBridge()?.restartAfterSetup === "function");

    async function start() {
      setError("");
      try {
        const { jobId: id } = await apiSend<{ jobId: string }>("/api/setup/install", "POST");
        setJobId(id);
      } catch (err) {
        setError(errMsg(err));
      }
    }

    start();
  }, [termsAccepted]);

  // Poll setup job progress
  useEffect(() => {
    if (!jobId) return;
    return pollJob(
      jobId,
      (nextJob) => {
        setJob(nextJob);
        if (nextJob.status === "done") {
          // The installer has verified readiness and is restarting the API.
          setCountdown(2);
        } else if (nextJob.status === "error") {
          setError(nextJob.error || t("Setup failed. Please check the console log below."));
        }
      },
      1000,
    );
  }, [jobId, t]);

  // Cleaned and filtered logs list. cleanJobLogs also splits \r-glued tqdm
  // redraws and collapses same-bar progress updates in place, so a long
  // "Downloading all files: 64%|…" download stays 1 live line, not 1 per step.
  const processedLogs = useMemo(() => (logsOpen ? cleanJobLogs(job?.logs) : []), [job?.logs, logsOpen]);
  // Merge word-wrapped installer output (uv splits `Downloading X` / `(size)`
  // across lines) so each download renders as one tidy row.
  const displayLogs = useMemo(() => mergeSetupLines(processedLogs), [processedLogs]);

  useEffect(() => {
    if (error) setLogsOpen(true);
  }, [error]);

  useEffect(() => () => launchRequest.current?.abort(), []);

  // Scroll only the console, keeping the welcome and progress in view.
  // biome-ignore lint/correctness/useExhaustiveDependencies: scroll when logs length changes
  useEffect(() => {
    const console = logsRef.current;
    if (logsOpen && console) console.scrollTop = console.scrollHeight;
  }, [displayLogs.length, logsOpen]);

  // Copy logs handler
  const handleCopyLogs = useCallback(() => {
    if (!displayLogs.length) return;
    const text = displayLogs.join("\n");
    navigator.clipboard
      .writeText(text)
      .then(() => {
        setCopied(true);
        toast(t("Console logs copied to clipboard"));
        setTimeout(() => setCopied(false), 2000);
      })
      .catch(() => {
        toast(t("Failed to copy logs to clipboard"), "error");
      });
  }, [displayLogs, t]);

  const finishSetup = useCallback(async () => {
    if (!jobId || job?.status !== "done" || completionStarted.current) return;
    completionStarted.current = true;
    setCountdown(null);
    const restart = setupBridge()?.restartAfterSetup;
    setRestarting(true);
    setError("");
    try {
      if (restart) {
        await restart(jobId);
        return;
      }
      const request = new AbortController();
      launchRequest.current = request;
      if (typeof installedInstance === "string") {
        await waitForApiGeneration(installedInstance, request.signal);
      }
      const status = await refreshSetup(true);
      if (request.signal.aborted) return;
      if (!status?.ready) throw new Error("Setup finished, but some required checks are incomplete.");
      onComplete();
    } catch (err) {
      if (launchRequest.current?.signal.aborted) return;
      completionStarted.current = false;
      setRestarting(false);
      setError(t(errMsg(err)));
    }
  }, [jobId, job?.status, installedInstance, onComplete, refreshSetup, t]);

  // Countdown to restart desktop or launch the browser UI.
  useEffect(() => {
    if (countdown === null) return;
    if (countdown <= 0) {
      void finishSetup();
      return;
    }
    const t = setTimeout(() => setCountdown(countdown - 1), 1000);
    return () => clearTimeout(t);
  }, [countdown, finishSetup]);

  // Retry setup
  async function retry() {
    setError("");
    setJob(null);
    setCountdown(null);
    completionStarted.current = false;
    setRestarting(false);
    setupPhase.current = 0;
    try {
      const { jobId: id } = await apiSend<{ jobId: string }>("/api/setup/install", "POST");
      setJobId(id);
    } catch (err) {
      setError(errMsg(err));
    }
  }

  // Derive checklist progress from the installer's structured stage, falling
  // back to log markers for jobs restored without one. Logs are capped
  // server-side (last few hundred lines) and early markers scroll out during
  // long downloads, so the furthest phase reached is latched and never
  // regresses. Each step's `phase` is the phase at which it is finished.
  const logsText = useMemo(() => job?.logs.join("\n") || "", [job?.logs]);

  const steps = useMemo(() => {
    const stage = job?.stage ? SETUP_PHASES[job.stage] : undefined;
    const phase =
      job?.status === "done" ? DONE_PHASE : Math.max(setupPhase.current, stage ?? 0, phaseFromLogs(logsText));
    setupPhase.current = phase;

    const rawSteps = [
      { id: "env", title: "Creating Python environment…", activity: "Preparing…", phase: 2 },
      { id: "engine", title: "Installing dependencies…", activity: "Installing…", phase: 3 },
      { id: "models", title: "Downloading models…", activity: "Downloading…", phase: 4 },
      { id: "ready", title: "Verifying installation…", activity: "Checking…", phase: DONE_PHASE },
    ];

    const nextPhase = Math.min(...rawSteps.map((step) => step.phase).filter((value) => value > phase));

    return rawSteps.map((step) => ({
      ...step,
      status: phase >= step.phase ? "done" : step.phase === nextPhase ? "running" : "pending",
    }));
  }, [job?.status, job?.stage, logsText]);

  const completedCount = steps.filter((s) => s.status === "done").length;
  const ambientProgress =
    job?.status === "done"
      ? 1
      : typeof job?.progress === "number" && Number.isFinite(job.progress)
        ? Math.max(0.08, Math.min(1, job.progress > 1 ? job.progress / 100 : job.progress))
        : Math.max(0.12, completedCount / steps.length);

  return (
    <div className="relative flex-1 min-h-full w-full flex flex-col items-center justify-center py-8 sm:py-12 px-2">
      <SetupAmbientDots active={termsAccepted} progress={ambientProgress} done={job?.status === "done"} />

      <div className="relative z-10 w-full max-w-xl mx-auto flex flex-col gap-5">
        {/* Centered Welcome Header — orbiting pill on active step, green once complete */}
        <header className="text-center space-y-3 pb-1">
          <div className="inline-flex items-center gap-2 text-[11px] font-medium text-[var(--muted)]">
            {!termsAccepted ? (
              <span className="setup-pill-orbit">
                <span>
                  <span className="font-mono text-[10px] text-[var(--muted)]">1</span>
                  <span>{t("Terms of Use")}</span>
                </span>
              </span>
            ) : (
              <span className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full border border-[color-mix(in_srgb,var(--ok)_28%,var(--border))] bg-[color-mix(in_srgb,var(--ok)_7%,var(--surface))] text-[var(--ok)] transition-colors">
                <Check size={11} aria-hidden="true" />
                <span>{t("Terms of Use")}</span>
              </span>
            )}

            <span aria-hidden="true" className="w-6 h-px bg-[var(--border)]" />

            {termsAccepted && job?.status !== "done" && !error ? (
              <span className="setup-pill-orbit">
                <span>
                  <span className="font-mono text-[10px] text-[var(--muted)]">2</span>
                  <span>{t("Setup")}</span>
                </span>
              </span>
            ) : (
              <span
                className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full border transition-colors ${
                  job?.status === "done"
                    ? "border-[color-mix(in_srgb,var(--ok)_28%,var(--border))] bg-[color-mix(in_srgb,var(--ok)_7%,var(--surface))] text-[var(--ok)]"
                    : error
                      ? "border-[var(--danger-border)] bg-[var(--danger-bg)] text-[var(--danger-text)]"
                      : "border-[var(--border)] bg-[var(--surface)]/50 text-[var(--muted)]"
                }`}
              >
                {job?.status === "done" ? (
                  <Check size={11} aria-hidden="true" />
                ) : (
                  <span className="font-mono text-[10px]">2</span>
                )}
                <span>{t("Setup")}</span>
              </span>
            )}
          </div>

          <div className="space-y-2">
            <h1 className="title text-[28px] sm:text-[32px] leading-tight text-[var(--heading)] m-0">
              {job?.status === "done" ? t("Applio is Ready") : t("Welcome to Applio")}
            </h1>
            <p className="field-help m-0 max-w-md mx-auto">
              {!termsAccepted
                ? t("Before you get started, here are a few basics for using Applio responsibly.")
                : job?.status === "done"
                  ? t("Your environment, voice conversion engine, and acoustic models are prepared.")
                  : t(
                      "We’ll prepare everything you need to start creating with your voice. Setup runs automatically.",
                    )}
            </p>
          </div>
        </header>

        {/* Step 1: Terms of Use (still dot-matrix backdrop) */}
        {!termsAccepted ? (
          <Card as="section" className="w-full space-y-5 bg-[var(--surface)]/92 backdrop-blur-md">
            <TermsAgreementBody privacyGuide={privacyGuide} />
            <div className="flex items-center justify-end pt-2 border-t border-[var(--border)]">
              <Button onClick={acceptTerms} iconAfter={<ArrowRight size={15} />}>
                {t("Accept & Continue")}
              </Button>
            </div>
          </Card>
        ) : (
          <>
            {/* Step 2: Automated Setup (animated progressive dot-matrix backdrop) */}
            <Card as="section" className="w-full space-y-5 bg-[var(--surface)]/92 backdrop-blur-md">
              <div className="flex flex-wrap gap-2 items-center justify-between text-xs text-[var(--text)]">
                <span className="font-semibold flex items-center gap-2 text-[var(--heading)]">
                  {error ? (
                    <XCircle size={15} className="text-[var(--err)]" />
                  ) : job?.status === "done" ? (
                    <CheckCircle2 size={15} className="text-[var(--ok)]" />
                  ) : (
                    <span className="size-2 rounded-full bg-[var(--accent)] animate-pulse" />
                  )}
                  <span>
                    {job?.status === "done"
                      ? t("Installation Complete")
                      : error
                        ? t("Failed")
                        : t("Automated Setup in Progress")}
                  </span>
                </span>
                <span className="text-[11px] font-mono tabular-nums text-[var(--muted)]">
                  {t("%s / %s Steps")
                    .replace("%s", String(completedCount))
                    .replace("%s", String(steps.length))}
                </span>
              </div>

              {!error && (
                <ProgressBar
                  progress={
                    job?.status === "done" ? 100 : job?.status === "running" ? job.progress : undefined
                  }
                  label={t("Automated Setup in Progress")}
                  activity={
                    job?.status === "done" ? (
                      t("Installation Complete")
                    ) : job ? (
                      <JobStage job={job} />
                    ) : (
                      t("Preparing…")
                    )
                  }
                />
              )}

              {/* Checklist */}
              <ol className="list-none m-0 p-0 space-y-2">
                {steps.map((step, index) => {
                  const isDone = step.status === "done";
                  const isFailed = !!error && step.status === "running";
                  const isRunning = step.status === "running" && !error;

                  return (
                    <li
                      key={step.id}
                      aria-current={isRunning || isFailed ? "step" : undefined}
                      className={`flex items-center justify-between gap-3 px-3 py-2.5 rounded-xl border transition-colors duration-200 ${
                        isDone
                          ? "bg-[color-mix(in_srgb,var(--ok)_5%,var(--input-bg))] border-[color-mix(in_srgb,var(--ok)_24%,var(--border))] text-[var(--text)]"
                          : isFailed
                            ? "bg-[var(--danger-bg)] border-[var(--danger-border)] text-[var(--text)]"
                            : isRunning
                              ? "bg-[var(--accent-soft)] border-[var(--focus-border)] text-[var(--heading)]"
                              : "bg-[var(--input-bg)] border-[var(--border)] text-[var(--muted)]"
                      }`}
                    >
                      <div className="flex items-center gap-3 min-w-0">
                        <div
                          aria-hidden="true"
                          className="size-6 rounded-full flex items-center justify-center shrink-0 border border-current/15 text-[11px] tabular-nums"
                        >
                          {isDone ? (
                            <CheckCircle2 className="size-3.5 text-[var(--ok)]" />
                          ) : isFailed ? (
                            <XCircle className="size-3.5 text-[var(--err)]" />
                          ) : isRunning ? (
                            <span className="size-2 rounded-full bg-[var(--accent)] animate-pulse" />
                          ) : (
                            <span className="font-mono tabular-nums lining-nums leading-none">
                              {index + 1}
                            </span>
                          )}
                        </div>
                        <p className="text-xs font-medium m-0 truncate">{t(step.title)}</p>
                      </div>

                      <Badge
                        variant={isDone ? "success" : isFailed ? "danger" : isRunning ? "info" : "neutral"}
                        dot={isRunning}
                        size="sm"
                      >
                        {isDone
                          ? t("Ready")
                          : isFailed
                            ? t("Failed")
                            : isRunning
                              ? t(step.activity)
                              : t("Queued")}
                      </Badge>
                    </li>
                  );
                })}
              </ol>
              {!error && job?.status !== "done" && (
                <p className="m-0 text-center text-[11.5px] leading-relaxed text-[var(--muted)]">
                  {t(
                    "Keep Applio open. This may take a few minutes, depending on your connection and computer.",
                  )}
                </p>
              )}
            </Card>

            {/* Error Alert */}
            {error && (
              <Alert
                variant="error"
                title={t("Setup Encountered an Issue")}
                copyText={[
                  "Applio Setup Error:",
                  error,
                  job?.id ? `Job ID: ${job.id}` : null,
                  job?.errorDetails
                    ? `\nError Details:\n${job.errorDetails}`
                    : job?.logs && job.logs.length > 0
                      ? `\nRecent Console Logs:\n${cleanJobLogs(job.logs).slice(-60).join("\n")}`
                      : null,
                ]
                  .filter(Boolean)
                  .join("\n")}
              >
                <div className="space-y-2">
                  <p className="m-0 leading-relaxed text-xs">{error}</p>
                  <div className="flex items-center gap-2 pt-1">
                    <Button onClick={retry} icon={<RefreshCw size={13} />}>
                      {t("Retry Automated Setup")}
                    </Button>
                  </div>
                </div>
              </Alert>
            )}

            <Disclosure
              title={t("Technical Details & Logs")}
              icon={<Terminal size={15} />}
              open={logsOpen}
              onToggle={setLogsOpen}
              className="w-full bg-[var(--surface)]/85 backdrop-blur-md"
            >
              {error && job?.errorDetails && (
                <div className="space-y-2">
                  <p className="m-0 text-xs font-semibold">{t("Failure details")}</p>
                  <pre className="m-0 max-h-48 overflow-auto whitespace-pre-wrap break-words rounded-lg bg-red-500/5 p-3 text-xs text-red-300 select-text">
                    {job.errorDetails}
                  </pre>
                </div>
              )}
              <CardHeader
                title={
                  <div className="flex items-center gap-2">
                    <span className="text-sm font-bold text-white">{t("Activity Details")}</span>
                    {job?.status === "running" && (
                      <Badge variant="neutral" dot size="sm">
                        {t("Live")}
                      </Badge>
                    )}
                    {job?.status === "done" && (
                      <Badge variant="neutral" size="sm">
                        {t("Complete")}
                      </Badge>
                    )}
                    {job?.status === "error" && (
                      <Badge variant="danger" size="sm">
                        {t("Error")}
                      </Badge>
                    )}
                  </div>
                }
                action={
                  <div className="flex items-center gap-2">
                    {displayLogs.length > 0 && (
                      <span className="text-[11px] text-neutral-400 tabular-nums">
                        {displayLogs.length} {displayLogs.length === 1 ? t("line") : t("lines")}
                      </span>
                    )}
                    <Button
                      variant="ghost"
                      onClick={handleCopyLogs}
                      disabled={!displayLogs.length}
                      title={t("Copy logs to clipboard")}
                      icon={copied ? <Check size={12} className="text-white" /> : <Copy size={12} />}
                    >
                      {copied ? t("Copied") : t("Copy")}
                    </Button>
                  </div>
                }
              />

              <div
                ref={logsRef}
                id="setup-console-logs"
                role="log"
                aria-live={logsOpen ? "polite" : "off"}
                aria-label={t("Live console output")}
                className="w-full p-3 sm:p-3.5 rounded-xl border border-white/5 bg-black/50 text-xs h-80 overflow-y-auto space-y-0.5 font-mono select-text scrollbar-thin"
              >
                {displayLogs.length ? (
                  displayLogs.map((entry, idx) =>
                    isHiddenSetupLine(entry) ? null : (
                      // biome-ignore lint/suspicious/noArrayIndexKey: append-only activity logs
                      <div key={`log-${idx}`} className="flex items-start gap-2 leading-relaxed">
                        <span className="text-neutral-600 text-[10px] select-none shrink-0 w-6 text-right tabular-nums pt-0.5">
                          {idx + 1}
                        </span>
                        <div className="flex-1 min-w-0">
                          <SetupLogLine text={entry} />
                        </div>
                      </div>
                    ),
                  )
                ) : (
                  <div className="h-full w-full flex items-center gap-2 justify-center text-neutral-500 text-xs italic">
                    <span className="w-1.5 h-1.5 rounded-full bg-white/40 animate-pulse" />
                    <span>{t("Initializing setup stream…")}</span>
                  </div>
                )}
              </div>
            </Disclosure>

            {/* Launch Button when Done */}
            {job?.status === "done" && (
              <div className="flex justify-end pt-1 animate-in fade-in duration-300">
                <Button
                  onClick={() => void finishSetup()}
                  disabled={restarting}
                  className="w-full sm:w-auto"
                  iconAfter={<ArrowRight size={16} />}
                >
                  {restarting
                    ? t(desktop ? "Restarting Applio…" : "Checking engine status…")
                    : countdown !== null
                      ? t(desktop ? "Restarting Applio (%ss)…" : "Entering Applio (%ss)…").replace(
                          "%s",
                          String(countdown),
                        )
                      : t(desktop ? "Restart Applio" : "Launch Applio")}
                </Button>
              </div>
            )}
          </>
        )}
      </div>
    </div>
  );
}
