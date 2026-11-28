"use client";

import {
  AlertCircle,
  ArrowRight,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Clock,
  Copy,
  Cpu,
  Layers,
  Loader2,
  Save,
  Search,
  StopCircle,
  Terminal,
} from "lucide-react";
import { useRouter } from "next/navigation";
import { useEffect, useMemo, useRef, useState } from "react";
import { JobError, JobStage } from "@/components/JobStatus";
import LogProgress from "@/components/LogProgress";
import { eventText, parseConsoleEvents, splitLogFragments } from "@/components/train/consoleEvents";
import { Alert, Badge, Button, Card, SegmentedControl, StatTile } from "@/components/ui";
import ProgressBar from "@/components/ui/ProgressBar";
import { errMsg, fetchModels, fileBasename, publishModel, stopJob } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { matchIndex } from "@/lib/model-index";
import { toast } from "@/lib/toast";
import { cleanJobLogs, type useJob } from "@/lib/useJob";

function pickBestCheckpoint(models: string[], name: string): string {
  if (!name) return "";
  const prefixes = [`training/${name}/`, `logs/${name}/`, `models/${name}/`];
  const candidates = models
    .map((raw) => {
      const norm = raw.replace(/\\/g, "/");
      return { raw, norm, file: norm.slice(norm.lastIndexOf("/") + 1) };
    })
    .filter(
      (m) =>
        prefixes.some((prefix) => m.norm.startsWith(prefix)) &&
        m.file.toLowerCase().endsWith(".pth") &&
        !m.file.startsWith("G_") &&
        !m.file.startsWith("D_"),
    );

  let bestEpoch: { raw: string; epoch: number; step: number } | null = null;
  for (const m of candidates) {
    if (!m.file.startsWith(`${name}_`)) continue;
    const match = m.file.slice(name.length + 1).match(/^(\d+)e_(\d+)s\.pth$/i);
    if (!match) continue;
    const epoch = Number.parseInt(match[1], 10);
    const step = Number.parseInt(match[2], 10);
    if (!bestEpoch || epoch > bestEpoch.epoch || (epoch === bestEpoch.epoch && step > bestEpoch.step)) {
      bestEpoch = { raw: m.raw, epoch, step };
    }
  }
  if (bestEpoch) return bestEpoch.raw;

  const exact = candidates.find((m) => m.file === `${name}.pth`);
  if (exact) return exact.raw;

  if (candidates.length > 0) return candidates[candidates.length - 1].raw;
  return `training/${name}/${name}.pth`;
}

interface TrainingConsoleProps {
  jobId: string | null;
  activity: ReturnType<typeof useJob>;
  modelName: string;
  totalEpochs?: number;
  onStop?: () => Promise<void> | void;
}

type LogLevel = "all" | "epochs" | "checkpoints" | "errors";

interface ParsedMetrics {
  currentEpoch: number | null;
  currentStep: number | null;
  loss: string | null;
  activePhase: 1 | 2 | 3 | 4 | 5; // 1: Preprocess, 2: Extract, 3: Train, 4: Index, 5: Done
}

export default function TrainingConsole({
  jobId,
  activity,
  modelName,
  totalEpochs = 200,
  onStop,
}: TrainingConsoleProps) {
  const { t } = useI18n();
  const router = useRouter();

  const { job, error, setError } = activity;
  const cleanedLogs = useMemo(() => cleanJobLogs(job?.logs), [job?.logs]);
  // A restored job keeps its submitted limit even if the form has reset or
  // been edited since launch.
  const submittedEpochs = job?.params?.totalEpoch;
  const epochLimit =
    typeof submittedEpochs === "number" && Number.isInteger(submittedEpochs) && submittedEpochs > 0
      ? submittedEpochs
      : totalEpochs;
  const [filterText, setFilterText] = useState("");
  const [level, setLevel] = useState<LogLevel>("all");
  const [autoScroll, setAutoScroll] = useState(true);
  const [copied, setCopied] = useState(false);
  const [collapsed, setCollapsed] = useState(false);
  const [elapsedSeconds, setElapsedSeconds] = useState(0);
  const [openingInference, setOpeningInference] = useState(false);
  const openingInferenceRef = useRef(false);
  const [publishing, setPublishing] = useState(false);
  const publishingRef = useRef(false);
  const [publishedResult, setPublishedResult] = useState<{
    jobId: string;
    pthPath: string;
    indexPath: string | null;
  } | null>(null);

  const effectiveModelName =
    (typeof job?.params?.modelName === "string" && job.params.modelName.trim()) || modelName.trim();
  const stepKind = typeof job?.params?.step === "string" ? job.params.step : undefined;
  const canTestInInference = stepKind !== "preprocess" && stepKind !== "extract";
  const canPublishModel = canTestInInference && Boolean(effectiveModelName);
  const published = publishedResult && job?.id === publishedResult.jobId ? publishedResult : null;
  const rawJobOutput = typeof job?.outputFile === "string" ? job.outputFile.trim() : "";
  const normJobOutput = rawJobOutput.replace(/\\/g, "/");
  const verifiedTrainPth =
    normJobOutput.toLowerCase().endsWith(".pth") &&
    (normJobOutput.startsWith("training/") || normJobOutput.startsWith("logs/"))
      ? rawJobOutput
      : undefined;
  const checkpointHint =
    published?.pthPath || (normJobOutput.toLowerCase().endsWith(".pth") ? rawJobOutput : "");

  const logEndRef = useRef<HTMLDivElement>(null);
  const logContainerRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!jobId) setElapsedSeconds(0);
  }, [jobId]);

  // Resume the elapsed counter from the job start time after remount/refresh.
  // biome-ignore lint/correctness/useExhaustiveDependencies: one-shot resume per job
  useEffect(() => {
    if (!job || elapsedSeconds !== 0) return;
    const started = new Date(job.createdAt).getTime();
    if (Number.isNaN(started)) return;
    const s = Math.floor((Date.now() - started) / 1000);
    if (s > 0) setElapsedSeconds(s);
  }, [job?.id]);

  const jobStatus = job?.status;
  useEffect(() => {
    if (jobStatus !== "running" && jobStatus !== "queued") return;
    const interval = setInterval(() => {
      setElapsedSeconds((s) => s + 1);
    }, 1000);
    return () => clearInterval(interval);
    // Only the status matters: depending on `job` would restart the timer on
    // every poll tick.
  }, [jobStatus]);

  const metrics: ParsedMetrics = useMemo(() => {
    let currentEpoch: number | null = null;
    let currentStep: number | null = null;
    let loss: string | null = null;
    let activePhase: 1 | 2 | 3 | 4 | 5 = 1;

    if (job?.status === "done") {
      activePhase = 5;
    }

    // Oldest -> newest so the latest line always wins and the phase only
    // moves forward. The previous newest-first scan let stale lines (e.g.
    // "audio" in old preprocess output) drag the stepper back to phase 1
    // mid-training.
    const raisePhase = (cur: 1 | 2 | 3 | 4 | 5, p: 1 | 2 | 3 | 4 | 5): 1 | 2 | 3 | 4 | 5 =>
      cur !== 5 && p > cur ? p : cur;

    for (const rawLine of splitLogFragments(cleanedLogs)) {
      const line = rawLine.toLowerCase();

      // The API's own pipeline markers are authoritative when present.
      if (line.includes(">>> [4/4]")) {
        activePhase = raisePhase(activePhase, 4);
      } else if (line.includes(">>> [3/4]")) {
        activePhase = raisePhase(activePhase, 3);
      } else if (line.includes(">>> [2/4]")) {
        activePhase = raisePhase(activePhase, 2);
      } else if (line.includes(">>> [1/4]")) {
        activePhase = raisePhase(activePhase, 1);
      } else if (activePhase !== 5) {
        if (line.includes("index") || line.includes("faiss") || line.includes("trained_ivf")) {
          activePhase = raisePhase(activePhase, 4);
        } else if (
          line.includes("epoch=") ||
          line.includes("step=") ||
          line.includes("epoch:") ||
          /\bstarting training\b/.test(line)
        ) {
          // "Starting training..." (engine) but NOT "Starting 1-Click
          // Training Pipeline" (API header): word adjacency distinguishes them.
          activePhase = raisePhase(activePhase, 3);
        } else if (
          line.includes("extract") ||
          line.includes("f0") ||
          line.includes("rmvpe") ||
          line.includes("contentvec")
        ) {
          activePhase = raisePhase(activePhase, 2);
        } else if (line.includes("preprocess") || line.includes("sliced") || line.includes("audio")) {
          activePhase = raisePhase(activePhase, 1);
        }
      }

      // Newest match wins: plain overwrite in oldest-first order.
      const mEpoch = rawLine.match(/epoch=(\d+)/i) || rawLine.match(/epoch:\s*(\d+)/i);
      if (mEpoch) currentEpoch = Number.parseInt(mEpoch[1], 10);

      const mStep = rawLine.match(/step=(\d+)/i) || rawLine.match(/step:\s*(\d+)/i);
      if (mStep) {
        currentStep = Number.parseInt(mStep[1], 10);
      }
      // tqdm fractions count batches within an epoch, not global optimizer steps.

      const mLoss =
        rawLine.match(/lowest_value=([0-9.]+)/i) ||
        rawLine.match(/loss_gen_all=([0-9.]+)/i) ||
        rawLine.match(/loss:\s*([0-9.]+)/i);
      if (mLoss) loss = mLoss[1];
    }

    return { currentEpoch, currentStep, loss, activePhase };
  }, [cleanedLogs, job?.status]);

  const displayedEvents = useMemo(() => {
    const terminal = job?.status === "done" || job?.status === "error";
    const events = parseConsoleEvents(cleanedLogs, terminal);
    const q = filterText.trim().toLowerCase();
    return events.filter((ev) => {
      const text = eventText(ev);
      const lower = text.toLowerCase();
      if (
        level === "epochs" &&
        ev.kind !== "epoch" &&
        !lower.includes("epoch=") &&
        !lower.includes("epoch:")
      ) {
        return false;
      }
      if (
        level === "checkpoints" &&
        !lower.includes("save") &&
        !lower.includes("checkpoint") &&
        !lower.includes(".pth")
      ) {
        return false;
      }
      if (
        level === "errors" &&
        ev.kind !== "error" &&
        !lower.includes("error") &&
        !lower.includes("fail") &&
        !lower.includes("exception")
      ) {
        return false;
      }
      // Text filter
      if (q && !lower.includes(q)) {
        return false;
      }
      return true;
    });
  }, [cleanedLogs, level, filterText, job?.status]);

  // Auto-scroll effect
  // biome-ignore lint/correctness/useExhaustiveDependencies: autoScroll toggle + new log updates
  useEffect(() => {
    if (autoScroll && logContainerRef.current) {
      logContainerRef.current.scrollTop = logContainerRef.current.scrollHeight;
    }
  }, [displayedEvents, autoScroll]);

  if (!jobId) return null;

  function copyAllLogs() {
    if (cleanedLogs.length === 0) return;
    navigator.clipboard.writeText(cleanedLogs.join("\n"));
    setCopied(true);
    toast(t("Console logs copied to clipboard"));
    setTimeout(() => setCopied(false), 2000);
  }

  async function handleStop() {
    if (onStop) {
      await onStop();
      return;
    }
    if (job?.id) {
      try {
        await stopJob(job.id);
        toast(t("Training job stop requested"));
      } catch (e) {
        setError(errMsg(e));
      }
    }
  }

  async function handleTestInInference() {
    if (openingInferenceRef.current) return;
    openingInferenceRef.current = true;
    setOpeningInference(true);
    try {
      const rawOutput = published?.pthPath || (typeof job?.outputFile === "string" ? job.outputFile : "");
      let pth = rawOutput.toLowerCase().endsWith(".pth") ? rawOutput : "";
      let idx = published?.indexPath || (rawOutput.toLowerCase().endsWith(".index") ? rawOutput : "");
      const { models, indexes } = await fetchModels(true).catch(() => ({ models: [], indexes: [] }));
      if (!pth) pth = pickBestCheckpoint(models, effectiveModelName);
      if (!idx) idx = matchIndex(pth, indexes);
      if (!pth) return;
      router.push(
        `/inference?model=${encodeURIComponent(pth)}${idx ? `&index=${encodeURIComponent(idx)}` : ""}`,
      );
    } finally {
      openingInferenceRef.current = false;
      setOpeningInference(false);
    }
  }

  async function handlePublishToModels() {
    if (!effectiveModelName || publishingRef.current) return;
    publishingRef.current = true;
    setPublishing(true);
    setError("");
    try {
      const res = await publishModel({
        modelName: effectiveModelName,
        ...(verifiedTrainPth ? { pthPath: verifiedTrainPth } : {}),
      });
      if (job?.id) {
        setPublishedResult({ jobId: job.id, pthPath: res.pthPath, indexPath: res.indexPath });
      }
      toast(t("Published to {path}", { path: res.pthPath }), "success");
    } catch (e) {
      const msg = errMsg(e);
      setError(msg);
      toast(msg, "error");
    } finally {
      publishingRef.current = false;
      setPublishing(false);
    }
  }

  const formatTime = (secs: number) => {
    const mins = Math.floor(secs / 60);
    const s = secs % 60;
    return `${mins.toString().padStart(2, "0")}:${s.toString().padStart(2, "0")}`;
  };

  // Epoch log lines can name an epoch that is still running. Use the backend's
  // measured batch progress rather than treating that epoch as completed.
  const progressPercent =
    job?.status === "done"
      ? 100
      : typeof job?.progress === "number" && Number.isFinite(job.progress)
        ? Math.max(0, Math.min(100, Math.round(job.progress)))
        : null;

  return (
    <Card
      as="section"
      className="space-y-5 animate-in fade-in duration-200"
      aria-label={t("Training Activity Console")}
    >
      <div className="flex items-center justify-between gap-3 flex-wrap">
        <div className="flex items-center gap-3 min-w-0">
          <div className="w-10 h-10 rounded-xl bg-white/5 border border-white/10 flex items-center justify-center shrink-0">
            <Cpu size={20} className="text-white" />
          </div>
          <div className="min-w-0">
            <div className="flex items-center gap-2 flex-wrap">
              <h3 className="text-base font-bold text-white m-0 truncate">
                {modelName ? `${t("Training:")} ${modelName}` : t("Training Project")}
              </h3>
              <Badge
                variant={
                  job?.status === "done"
                    ? "success"
                    : job?.status === "running"
                      ? "info"
                      : job?.status === "error"
                        ? "danger"
                        : "neutral"
                }
                dot
                size="sm"
              >
                {job?.status === "done"
                  ? t("Completed")
                  : job?.status === "running"
                    ? t("In Progress")
                    : job?.status === "error"
                      ? t("Failed")
                      : t("Queued")}
              </Badge>
            </div>
            <div className="flex items-center gap-3 text-xs text-neutral-400 mt-0.5">
              <span className="flex items-center gap-1">
                <Clock size={12} className="text-neutral-400" />
                <span>{formatTime(elapsedSeconds)}</span>
              </span>
            </div>
          </div>
        </div>

        <div className="flex items-center gap-2 shrink-0">
          {(job?.status === "running" || job?.status === "queued") && (
            <Button
              variant="danger"
              onClick={handleStop}
              aria-label={t("Stop training job")}
              icon={<StopCircle size={14} />}
            >
              {t("Stop Training")}
            </Button>
          )}

          <Button
            variant="ghost"
            onClick={() => setCollapsed(!collapsed)}
            aria-label={collapsed ? t("Expand console") : t("Collapse console")}
            icon={collapsed ? <ChevronDown size={14} /> : <ChevronUp size={14} />}
          >
            <span className="hidden sm:inline">{collapsed ? t("Expand") : t("Collapse")}</span>
          </Button>
        </div>
      </div>

      {/* Runtime Error alert */}
      {error && (
        <Alert variant="error" onDismiss={() => setError("")}>
          {error}
        </Alert>
      )}

      {job?.status === "error" && !error && (
        <JobError
          message={job.error || t("Training failed.")}
          details={job.errorDetails}
          logs={cleanedLogs}
          jobId={job.id}
        />
      )}

      {/* 2. Pipeline Phase Stepper */}
      <div className="grid grid-cols-1 sm:grid-cols-2 xl:grid-cols-4 gap-2">
        {[
          { step: 1, title: t("Preprocessing"), desc: t("Slice & Normalize") },
          { step: 2, title: t("Feature Extraction"), desc: t("Pitch & Embeddings") },
          { step: 3, title: t("Model Training"), desc: t("Epochs & Loss") },
          { step: 4, title: t("Index Building"), desc: t("FAISS Feature Index") },
        ].map((phase) => {
          const isDone = metrics.activePhase > phase.step || job?.status === "done";
          const isCurrent = metrics.activePhase === phase.step && job?.status === "running";

          return (
            <div
              key={phase.step}
              className={`p-3 rounded-xl border transition-colors ${
                isDone
                  ? "bg-white/[0.03] border-white/20 text-white"
                  : isCurrent
                    ? "bg-white/10 border-white text-white shadow-sm"
                    : "bg-black/20 border-white/5 text-neutral-400"
              }`}
            >
              <div className="flex items-center justify-between mb-1">
                <span className="text-[10px] font-semibold tracking-wider uppercase">
                  {t("Phase")} {phase.step}
                </span>
                {isDone ? (
                  <CheckCircle2 size={13} className="text-white" />
                ) : isCurrent ? (
                  <div className="w-2 h-2 rounded-full bg-white animate-pulse" />
                ) : (
                  <div className="w-1.5 h-1.5 rounded-full bg-neutral-600" />
                )}
              </div>
              <p className="text-xs font-semibold m-0 text-white truncate">{phase.title}</p>
              <p className="text-[10px] text-neutral-400 m-0 mt-0.5 truncate">{phase.desc}</p>
            </div>
          );
        })}
      </div>

      {/* 3. Live KPI Stat Cards */}
      <div className="grid grid-cols-2 sm:grid-cols-4 gap-3">
        <StatTile
          label={t("Epoch Progress")}
          value={
            <div className="flex items-baseline gap-1.5">
              <span>{metrics.currentEpoch !== null ? metrics.currentEpoch : "—"}</span>
              <span className="text-xs text-neutral-400 font-normal">/ {epochLimit}</span>
            </div>
          }
        >
          {(job?.status === "running" || job?.status === "queued" || progressPercent !== null) && (
            <div className="mt-2">
              <ProgressBar
                progress={job?.status === "queued" ? undefined : progressPercent}
                label={t("Epoch Progress")}
                activity={
                  job && job.status !== "done" && job.status !== "error" ? (
                    <JobStage job={job} />
                  ) : job?.status === "error" ? (
                    t("Failed")
                  ) : (
                    t("Training Completed Successfully")
                  )
                }
                showValue={false}
              />
            </div>
          )}
        </StatTile>

        <StatTile
          label={t("Training Steps")}
          value={metrics.currentStep !== null ? metrics.currentStep.toLocaleString() : "—"}
          subtext={t("Gradient updates")}
        />

        <StatTile
          label={t("Generator Loss")}
          value={metrics.loss !== null ? metrics.loss : "—"}
          subtext={t("Lowest rolling loss")}
        />

        <StatTile
          label={t("Active Status")}
          value={
            <span className="capitalize">
              {job?.status === "running" ? t("Training") : job?.status || t("Idle")}
            </span>
          }
          subtext={
            metrics.activePhase === 1
              ? t("Slicing audio")
              : metrics.activePhase === 2
                ? t("Extracting pitch")
                : metrics.activePhase === 3
                  ? t("Training network")
                  : metrics.activePhase === 4
                    ? t("Building index")
                    : t("Ready")
          }
        />
      </div>

      {/* 4. Celebratory Completion Banner */}
      {job?.status === "done" && (
        <div className="p-4 rounded-xl border border-white/20 bg-white/5 space-y-3">
          <div className="flex items-center gap-2.5">
            <div className="w-7 h-7 rounded-lg bg-white flex items-center justify-center shrink-0">
              <Check size={16} className="text-black" />
            </div>
            <div className="min-w-0">
              <h4 className="text-sm font-bold text-white m-0">{t("Training Completed Successfully")}</h4>
              <p className="text-xs text-neutral-400 m-0 mt-0.5">
                {t("Your voice model weights and feature index have been saved and are ready to use.")}
              </p>
              {(published || checkpointHint) && (
                <p className="text-xs text-neutral-400 m-0 mt-1 truncate" role="status">
                  {published
                    ? t("Published to {path}", { path: published.pthPath })
                    : `${t("Checkpoint")}: ${fileBasename(checkpointHint)}`}
                </p>
              )}
            </div>
          </div>

          <div className="action-row [--action-column:11rem]">
            {canTestInInference && (
              <Button
                onClick={handleTestInInference}
                disabled={openingInference}
                iconAfter={<ArrowRight size={14} />}
              >
                {t("Test in Inference")}
              </Button>
            )}
            {canPublishModel && (
              <Button
                variant="ghost"
                onClick={handlePublishToModels}
                loading={publishing}
                icon={published ? <Check size={14} /> : <Save size={14} />}
              >
                {published ? t("Published to Models") : t("Publish to Models")}
              </Button>
            )}
            <Button href="/models" variant="ghost" icon={<Layers />}>
              {t("View in Models Library")}
            </Button>
          </div>
        </div>
      )}

      {/* 5. Embedded App Console Output */}
      {!collapsed && (
        <div className="space-y-2 pt-1">
          {/* Console Controls Bar */}
          <div className="flex items-center justify-between gap-2 flex-wrap text-xs text-neutral-400">
            <div className="flex items-center gap-1.5">
              <Terminal size={14} className="text-white" />
              <span className="font-semibold text-white">{t("Activity Log")}</span>
              <span className="text-[11px] text-neutral-400">
                ({t("{count} events", { count: displayedEvents.length })})
              </span>
            </div>

            <div className="flex items-center gap-2 flex-wrap">
              {/* Level Filter Pills */}
              <SegmentedControl<LogLevel>
                value={level}
                onChange={setLevel}
                ariaLabel={t("Activity Log")}
                options={[
                  { value: "all", label: t("All") },
                  { value: "epochs", label: t("Epochs") },
                  { value: "checkpoints", label: t("Saves") },
                  { value: "errors", label: t("Errors") },
                ]}
              />

              <div className="relative flex items-center gap-1.5 px-1">
                <Search size={12} className="text-neutral-500 shrink-0" aria-hidden="true" />
                <input
                  type="text"
                  aria-label={t("Filter logs…")}
                  placeholder={t("Filter logs…")}
                  value={filterText}
                  onChange={(e) => setFilterText(e.target.value)}
                  className="h-7 w-32 sm:w-44 text-xs bg-transparent border-0 rounded-none px-0 text-white placeholder:text-neutral-600 focus:outline-none"
                />
              </div>

              {/* Auto scroll toggle */}
              <Button
                variant="ghost"
                onClick={() => setAutoScroll(!autoScroll)}
                aria-pressed={autoScroll}
                title={t("Toggle auto-scroll")}
              >
                {t("Auto-scroll")}
              </Button>

              {/* Copy logs */}
              <Button
                variant="ghost"
                onClick={copyAllLogs}
                aria-label={t("Copy logs")}
                icon={copied ? <Check size={12} className="text-white" /> : <Copy size={12} />}
              >
                {copied ? t("Copied") : t("Copy")}
              </Button>
            </div>
          </div>

          {/* Console Output Window */}
          <div
            ref={logContainerRef}
            className="h-64 sm:h-72 overflow-y-auto rounded-xl bg-black/60 border border-white/10 p-3 space-y-2 text-xs select-text"
            role="log"
            aria-live="polite"
          >
            {displayedEvents.length === 0 ? (
              <p className="text-neutral-400 text-xs italic m-0 p-2">
                {job?.status === "queued"
                  ? t("Queued for training execution…")
                  : t("Waiting for activity stream…")}
              </p>
            ) : (
              displayedEvents.map((ev) => {
                if (ev.kind === "phase") {
                  return (
                    <div key={ev.key} className="flex items-center gap-2.5 pt-1">
                      <span className="w-5 h-5 rounded-md bg-white text-black text-[10px] font-bold flex items-center justify-center shrink-0">
                        {ev.index}
                      </span>
                      <span className="text-xs font-semibold text-white truncate">{t(ev.title)}</span>
                      <span className="text-[10px] text-neutral-500 tabular-nums shrink-0">
                        {ev.index}/{ev.total}
                      </span>
                      <span className="flex-1 h-px bg-white/10" aria-hidden="true" />
                    </div>
                  );
                }
                if (ev.kind === "progress") {
                  return (
                    <LogProgress
                      key={ev.key}
                      label={t(ev.phase) || t("Working…")}
                      percent={ev.percent}
                      detail={ev.detail}
                    />
                  );
                }
                if (ev.kind === "task") {
                  const runningTask = ev.status === "running";
                  return (
                    <LogProgress
                      key={ev.key}
                      label={t(ev.title)}
                      percent={ev.percent}
                      detail={ev.detail}
                      meta={ev.meta}
                      value={ev.duration ?? undefined}
                      active={runningTask}
                      icon={
                        runningTask ? (
                          <Loader2 size={16} className="mt-0.5 animate-spin text-neutral-300 shrink-0" />
                        ) : ev.percent === 100 ? (
                          <CheckCircle2 size={16} className="mt-0.5 text-emerald-400 shrink-0" />
                        ) : undefined
                      }
                    />
                  );
                }

                if (ev.kind === "epoch") {
                  const isBest = ev.loss !== null && ev.loss.epoch === ev.epoch && ev.loss.step === ev.step;
                  return (
                    <div
                      key={ev.key}
                      className="flex items-center gap-3 px-2.5 py-2 rounded-lg bg-white/[0.03] border border-white/5 tabular-nums flex-wrap"
                    >
                      <span className="text-[10px] font-bold px-1.5 py-0.5 rounded bg-white text-black shrink-0">
                        {t("Epoch")} {ev.epoch}
                      </span>
                      <span className="text-[11px] text-neutral-300">
                        {t("step")} {ev.step.toLocaleString()}
                      </span>
                      <span className="flex items-center gap-1 text-[11px] text-neutral-400">
                        <Clock size={11} className="text-neutral-500" />
                        {ev.time}
                      </span>
                      <span className="text-[11px] text-neutral-400">
                        {ev.speed}
                        {t("/ep")}
                      </span>
                      {ev.loss && (
                        <span className="ml-auto flex items-center gap-1.5 text-[11px]">
                          <span className="text-neutral-500">{t("loss")}</span>
                          <span
                            className={`font-semibold ${isBest ? "text-emerald-400" : "text-neutral-200"}`}
                          >
                            {ev.loss.value}
                          </span>
                          {isBest && (
                            <span className="text-[9px] font-bold uppercase tracking-wider px-1.5 py-0.5 rounded bg-emerald-500/15 text-emerald-400 border border-emerald-500/30">
                              {t("best")}
                            </span>
                          )}
                        </span>
                      )}
                    </div>
                  );
                }
                if (ev.kind === "save") {
                  return (
                    <div
                      key={ev.key}
                      className="flex items-center gap-2.5 px-2.5 py-2 rounded-lg bg-white/[0.03] border border-white/5 tabular-nums flex-wrap"
                      title={ev.filename}
                    >
                      <span className="w-6 h-6 rounded-lg bg-white/10 flex items-center justify-center shrink-0">
                        <Save size={13} className="text-white" />
                      </span>
                      <span className="text-[11px] text-neutral-200 font-medium truncate min-w-0 flex-1">
                        {ev.filename}
                      </span>
                      <span className="text-[10px] font-bold px-1.5 py-0.5 rounded bg-white/10 text-white shrink-0">
                        {t("Epoch")} {ev.epoch}
                      </span>
                      {ev.step !== null && (
                        <span className="text-[10px] text-neutral-400 shrink-0">
                          {t("step")} {ev.step.toLocaleString()}
                        </span>
                      )}
                    </div>
                  );
                }
                if (ev.kind === "error") {
                  return (
                    <div
                      key={ev.key}
                      className="flex items-start gap-2 p-2.5 rounded-lg bg-red-500/10 border border-red-500/25"
                    >
                      <AlertCircle size={13} className="text-red-400 shrink-0 mt-0.5" />
                      <div className="flex-1 min-w-0 space-y-0.5">
                        {ev.lines.map((l) => (
                          <p key={l.key} className="text-[11px] text-red-300 m-0 leading-relaxed break-words">
                            {l.text}
                          </p>
                        ))}
                      </div>
                    </div>
                  );
                }
                return (
                  <div key={ev.key} className="flex items-start gap-2 py-0.5">
                    <span
                      className={`mt-[7px] w-1 h-1 rounded-full shrink-0 ${
                        ev.tone === "success" ? "bg-emerald-400" : "bg-neutral-600"
                      }`}
                      aria-hidden="true"
                    />
                    <span
                      className={`flex-1 leading-relaxed break-words ${
                        ev.tone === "success"
                          ? "text-neutral-100 font-medium"
                          : ev.tone === "muted"
                            ? "text-neutral-500"
                            : "text-neutral-300"
                      }`}
                    >
                      {ev.text}
                    </span>
                  </div>
                );
              })
            )}
            <div ref={logEndRef} />
          </div>
        </div>
      )}
    </Card>
  );
}
