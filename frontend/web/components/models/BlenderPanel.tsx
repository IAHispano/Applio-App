"use client";

import { Layers, RefreshCw, Sparkles } from "lucide-react";
import { useEffect, useState } from "react";
import { JobPanelContent } from "@/components/JobPanel";
import { Alert, Badge, Button, Card, CardHeader, Disclosure, FileInput } from "@/components/ui";
import ModelDropdown from "@/components/ui/ModelDropdown";
import SettingHelp from "@/components/ui/SettingHelp";
import { errMsg, fetchModels, fileBasename, postForm } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { SETTING_HELP } from "@/lib/setting-help";
import { usePersistentJob } from "@/lib/useJob";
import { useWorkspaceState } from "@/lib/workspace-state";

const PRESET_RATIOS = [0.25, 0.5, 0.75] as const;

export default function BlenderPanel() {
  const { t } = useI18n();
  const [models, setModels] = useWorkspaceState<string[]>("BlenderPanel:models:models", []);
  const [name, setName] = useWorkspaceState("BlenderPanel:models:name", "");
  const [p1, setP1] = useWorkspaceState("BlenderPanel:models:p1", "");
  const [p2, setP2] = useWorkspaceState("BlenderPanel:models:p2", "");
  const [f1, setF1] = useWorkspaceState<File | null>("BlenderPanel:models:f1", null);
  const [f2, setF2] = useWorkspaceState<File | null>("BlenderPanel:models:f2", null);
  const [ratio, setRatio] = useWorkspaceState("BlenderPanel:models:ratio", 0.5);
  const { jobId, setJobId, activity } = usePersistentJob("blender");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    fetchModels()
      .then((m) => {
        const checkpoints = m.models.filter((model) => model.toLowerCase().endsWith(".pth"));
        setModels(checkpoints);
        if (checkpoints[0]) setP1((current) => current || checkpoints[0]);
        if (checkpoints[1]) setP2((current) => current || checkpoints[1]);
      })
      .catch(() => {});
  }, [setP2, setP1, setModels]);

  async function onSubmit(e: React.FormEvent) {
    e.preventDefault();
    setError("");
    if (!name || (!p1 && !f1) || (!p2 && !f2)) {
      setError(t("Name and two models are required (path or upload)."));
      return;
    }
    if ([f1?.name || p1, f2?.name || p2].some((model) => !model.toLowerCase().endsWith(".pth"))) {
      setError(t("Blending requires .pth voice models; ONNX files are not supported."));
      return;
    }
    const picked = [f1?.name || p1, f2?.name || p2].map((s) => s.split(/[\\/]/).pop() || "");
    if (picked.some((n) => n.startsWith("G_") || n.startsWith("D_"))) {
      setError(
        t("Training checkpoints (G_*.pth / D_*.pth) can't be blended. Use exported inference .pth files."),
      );
      return;
    }
    setBusy(true);
    try {
      const fd = new FormData();
      fd.append("modelName", name);
      fd.append("pthPath1", p1);
      fd.append("pthPath2", p2);
      if (f1) fd.append("pth_file_1", f1);
      if (f2) fd.append("pth_file_2", f2);
      fd.append("ratio", String(ratio));
      const { jobId: id } = await postForm<{ jobId: string }>("/api/voice-blender", fd);
      setJobId(id);
    } catch (err) {
      setError(errMsg(err) || t("Submit failed"));
    } finally {
      setBusy(false);
    }
  }

  const pct1 = Math.round(ratio * 100);
  const pct2 = 100 - pct1;
  const label1 = (f1?.name || fileBasename(p1)).replace(/\.(pth|onnx)$/i, "") || t("Model 1");
  const label2 = (f2?.name || fileBasename(p2)).replace(/\.(pth|onnx)$/i, "") || t("Model 2");

  return (
    <form onSubmit={onSubmit} className="page-stack">
      {error && (
        <Alert variant="error" onDismiss={() => setError("")}>
          {error}
        </Alert>
      )}

      {/* Two side-by-side source models */}
      <div className="grid grid-cols-1 lg:grid-cols-2 card-grid">
        {[
          { number: 1, path: p1, file: f1, setPath: setP1, setFile: setF1, pct: pct1 },
          { number: 2, path: p2, file: f2, setPath: setP2, setFile: setF2, pct: pct2 },
        ].map((source) => (
          <Card key={source.number} className="space-y-4">
            <CardHeader
              icon={<Layers size={18} />}
              title={t(source.number === 1 ? "Model 1" : "Model 2")}
              description={t(SETTING_HELP.blendModel)}
              action={<Badge variant="neutral">{source.pct}%</Badge>}
            />
            <label className="sr-only" htmlFor={`blend-model-${source.number}`}>
              {t(source.number === 1 ? "Model 1" : "Model 2")}
            </label>
            <ModelDropdown
              id={`blend-model-${source.number}`}
              models={models}
              selectedModel={source.file ? "" : source.path}
              onSelect={(path) => {
                source.setPath(path);
                source.setFile(null);
              }}
              onUnload={() => source.setPath("")}
              onRefresh={() => {
                void fetchModels(true)
                  .then((data) =>
                    setModels(data.models.filter((model) => model.toLowerCase().endsWith(".pth"))),
                  )
                  .catch((err) => setError(errMsg(err)));
              }}
            />
            <div className="space-y-2">
              <label htmlFor={`blend-file-${source.number}`}>
                {t(source.number === 1 ? "Or upload Model 1 file" : "Or upload Model 2 file")}
              </label>
              <FileInput
                key={source.file?.name || "empty"}
                id={`blend-file-${source.number}`}
                accept=".pth"
                placeholder={source.file?.name}
                onFileSelect={source.setFile}
              />
              {source.file && (
                <Button variant="ghost" className="app-button-compact" onClick={() => source.setFile(null)}>
                  {t("Clear file selection")}
                </Button>
              )}
            </div>
            <Disclosure title={t("Advanced Settings")}>
              <div className="space-y-2 pt-2">
                <label htmlFor={`blend-path-${source.number}`}>
                  {t(source.number === 1 ? "Path to first model" : "Path to second model")}
                </label>
                <input
                  id={`blend-path-${source.number}`}
                  type="text"
                  value={source.path}
                  placeholder={`logs/model${source.number}.pth`}
                  onChange={(event) => {
                    source.setPath(event.target.value);
                    source.setFile(null);
                  }}
                />
              </div>
            </Disclosure>
          </Card>
        ))}
      </div>

      {/* Prominent direct drag-between-models Blend Crossfader */}
      <Card className="space-y-5">
        <CardHeader
          icon={<Sparkles size={18} />}
          title={t("Model Fusion & Blending")}
          description={t("Choose how much of Model 1 to keep. The rest comes from Model 2.")}
          action={
            <div className="flex items-center gap-1.5">
              {PRESET_RATIOS.map((preset) => {
                const active = Math.abs(ratio - preset) < 0.005;
                return (
                  <button
                    key={preset}
                    type="button"
                    onClick={() => setRatio(preset)}
                    className={`h-7 px-2.5 rounded-md text-[11px] font-mono tabular-nums border transition-colors ${
                      active
                        ? "border-[var(--focus-border)] bg-[var(--accent-soft)] text-[var(--heading)]"
                        : "border-[var(--border)] bg-transparent text-[var(--muted)] hover:text-[var(--heading)] hover:bg-[var(--surface)]"
                    }`}
                  >
                    {Math.round(preset * 100)}/{Math.round((1 - preset) * 100)}
                  </button>
                );
              })}
              <Button
                variant="ghost"
                className="app-button-compact"
                icon={<RefreshCw size={13} />}
                onClick={() => setRatio(0.5)}
              >
                {t("Reset defaults")}
              </Button>
            </div>
          }
        />

        {/* Visual Crossfader Rail spanning directly between Model 1 and Model 2 */}
        <div className="rounded-xl border border-[var(--border)] bg-[var(--input-bg)] p-4 sm:p-5 space-y-4">
          <div className="flex items-end justify-between gap-4">
            <div className="min-w-0">
              <span className="text-[11px] uppercase tracking-wider text-[var(--muted)] block">
                {t("Model 1")}
              </span>
              <div className="flex items-baseline gap-2 min-w-0 mt-0.5">
                <span className="text-2xl font-mono font-semibold tabular-nums text-[var(--heading)]">
                  {pct1}%
                </span>
                <span className="text-xs text-[var(--muted)] truncate" title={label1}>
                  {label1}
                </span>
              </div>
            </div>

            <div className="min-w-0 text-right">
              <span className="text-[11px] uppercase tracking-wider text-[var(--muted)] block">
                {t("Model 2")}
              </span>
              <div className="flex items-baseline justify-end gap-2 min-w-0 mt-0.5">
                <span className="text-xs text-[var(--muted)] truncate" title={label2}>
                  {label2}
                </span>
                <span className="text-2xl font-mono font-semibold tabular-nums text-[var(--heading)]">
                  {pct2}%
                </span>
              </div>
            </div>
          </div>

          {/* Interactive crossfader track */}
          <div className="relative h-9 flex items-center select-none">
            <div
              aria-hidden="true"
              className="w-full h-3 rounded-full overflow-hidden flex border border-[var(--border)] bg-[var(--surface)]"
            >
              <div
                className="h-full bg-[var(--accent)] transition-[width] duration-75"
                style={{ width: `${pct1}%` }}
              />
              <div className="h-full flex-1 bg-white/15" />
            </div>
            {/* Center detent tick */}
            <span
              aria-hidden="true"
              className="pointer-events-none absolute left-1/2 -translate-x-1/2 h-5 w-px bg-white/25"
            />
            {/* Thumb positioned directly on the split */}
            <span
              aria-hidden="true"
              className="pointer-events-none absolute top-1/2 -translate-y-1/2 -translate-x-1/2 size-5 rounded-full bg-[var(--heading)] border-2 border-[var(--bg)] shadow-md transition-[left] duration-75"
              style={{ left: `${pct1}%` }}
            />
            <label htmlFor="blend-ratio" className="sr-only">
              {t("Blend Ratio")}
            </label>
            <input
              id="blend-ratio"
              type="range"
              min={0}
              max={100}
              step={1}
              value={pct1}
              aria-label={t("Blend Ratio")}
              aria-valuetext={`${label1} ${pct1}%, ${label2} ${pct2}%`}
              onChange={(event) => setRatio(Number(event.target.value) / 100)}
              className="absolute inset-0 w-full h-full opacity-0 cursor-ew-resize m-0"
            />
          </div>
        </div>

        {/* Output Name & Fuse CTA in one clean bar */}
        <div className="grid grid-cols-1 sm:grid-cols-[minmax(0,1fr)_auto] gap-3 items-end pt-1">
          <div className="space-y-1.5 min-w-0">
            <label htmlFor="blend-model-name">{t("Model Name")}</label>
            <input
              id="blend-model-name"
              type="text"
              value={name}
              onChange={(event) => setName(event.target.value)}
              placeholder={t("my-fusion")}
              aria-describedby="blend-model-name-help"
            />
            <SettingHelp text={t(SETTING_HELP.modelName)} controlId="blend-model-name" />
          </div>
          <Button
            type="submit"
            loading={busy}
            disabled={!name.trim() || (!p1 && !f1) || (!p2 && !f2)}
            icon={<Layers size={16} />}
            className="sm:mb-5"
          >
            {busy ? t("Blending…") : t("Fuse Models")}
          </Button>
        </div>

        <JobPanelContent jobId={jobId} activity={activity} embedded />
      </Card>
    </form>
  );
}
