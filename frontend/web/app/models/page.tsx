"use client";

import {
  Database,
  Download,
  FileCheck,
  FileDown,
  FileX,
  Folder,
  Info,
  Layers,
  RefreshCw,
  Search,
  Sparkles,
  Trash2,
  X,
} from "lucide-react";
import { useRouter } from "next/navigation";
import { useCallback, useEffect, useMemo, useState } from "react";
import PageHeader from "@/components/layout/PageHeader";
import BlenderPanel from "@/components/models/BlenderPanel";
import DownloadPanel from "@/components/models/DownloadPanel";
import ModelInfoCard, { type ModelMetadata } from "@/components/models/ModelInfoCard";
import {
  Button,
  Card,
  CardHeader,
  CustomSelect,
  EmptyState,
  IconButton,
  Modal,
  SegmentedControl,
} from "@/components/ui";
import SettingHelp from "@/components/ui/SettingHelp";
import { apiGet, apiSend, errMsg } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { SETTING_HELP } from "@/lib/setting-help";
import { notifyDownload } from "@/lib/toast";
import { useWorkspaceState } from "@/lib/workspace-state";

interface ModelItem {
  id: string;
  name: string;
  pthPath: string;
  pthSize: number;
  indexPath: string | null;
  indexSize: number | null;
  modifiedAt: string;
  folder: string;
}

interface ModelGroup {
  key: string;
  title: string;
  folder: string;
  models: ModelItem[];
  totalSize: number;
  modifiedAt: string;
}

interface CheckpointPosition {
  epoch: number;
  step: number;
}

type Section = "library" | "download" | "blend" | "inspect" | "export";
const libraryPageSize = 48;

// Training saves every checkpoint in the same folder as
// "<name>_<epoch>e_<step>s.pth" (or "<name>.pth" for a final/exported model).
function checkpointBase(name: string): string {
  return name.replace(/_\d+e_\d+s$/i, "");
}

function checkpointPosition(model: ModelItem): CheckpointPosition | null {
  const match = model.name.match(/_(\d+)e_(\d+)s$/i);
  if (!match) return null;
  return { epoch: Number(match[1]), step: Number(match[2]) };
}

function compareCheckpoints(left: ModelItem, right: ModelItem): number {
  const a = checkpointPosition(left);
  const b = checkpointPosition(right);
  // A plain "<name>.pth" is the final export, so keep it at the top.
  if (a && b) return b.epoch - a.epoch || b.step - a.step;
  if (a) return 1;
  if (b) return -1;
  const pth = (model: ModelItem) => (model.pthPath.toLowerCase().endsWith(".pth") ? 0 : 1);
  return pth(left) - pth(right) || left.pthPath.localeCompare(right.pthPath);
}

function groupModels(models: ModelItem[]): ModelGroup[] {
  const grouped = new Map<string, ModelItem[]>();
  for (const model of models) {
    const key = `${model.folder}:${checkpointBase(model.name)}`;
    const entries = grouped.get(key);
    if (entries) entries.push(model);
    else grouped.set(key, [model]);
  }
  return Array.from(grouped, ([key, entries]) => {
    const sorted = [...entries].sort(compareCheckpoints);
    const folderName = entries[0].folder === "root" ? "" : entries[0].folder.split("/").pop() || "";
    const base = checkpointBase(entries[0].name);
    return {
      key,
      title: folderName && folderName !== base ? `${folderName} · ${base}` : folderName || base,
      folder: entries[0].folder,
      models: sorted,
      totalSize: entries.reduce((total, model) => total + model.pthSize, 0),
      modifiedAt: entries.reduce(
        (latest, model) => (model.modifiedAt > latest ? model.modifiedAt : latest),
        "",
      ),
    };
  });
}

function checkpointLabel(
  model: ModelItem,
  t: (key: string, vars?: Record<string, string | number>) => string,
) {
  const position = checkpointPosition(model);
  if (position) {
    return t("Epoch {epoch} · Step {step}", { epoch: position.epoch, step: position.step });
  }
  const extension = model.pthPath.split(".").pop()?.toUpperCase();
  return extension ? `${t("Final checkpoint")} (${extension})` : t("Final checkpoint");
}

function formatBytes(bytes: number): string {
  if (!bytes || bytes === 0) return "0 B";
  const k = 1024;
  const sizes = ["B", "KB", "MB", "GB"];
  const i = Math.floor(Math.log(bytes) / Math.log(k));
  return `${(bytes / k ** i).toFixed(1)} ${sizes[i]}`;
}

export default function ModelsPage() {
  const router = useRouter();
  const { t } = useI18n();
  const [section, setSection] = useWorkspaceState<Section>("page:models:section", "library");

  // Library state
  const [models, setModels] = useWorkspaceState<ModelItem[]>("page:models:models", []);
  const [loading, setLoading] = useState(false);
  const [search, setSearch] = useWorkspaceState("page:models:search", "");
  const [libraryPage, setLibraryPage] = useState(0);
  const [error, setError] = useState("");
  const [deleteTargets, setDeleteTargets] = useState<ModelItem[]>([]);
  const [deleting, setDeleting] = useState(false);
  const [selected, setSelected] = useWorkspaceState<Set<string>>("page:models:selected", new Set());
  const [checkpointSelection, setCheckpointSelection] = useWorkspaceState<Record<string, string>>(
    "page:models:checkpointSelection",
    {},
  );

  // Inspect modal state
  const [inspectModal, setInspectModal] = useState<ModelItem | null>(null);
  const [inspectMeta, setInspectMeta] = useWorkspaceState<ModelMetadata | null>(
    "page:models:inspectMeta",
    null,
  );
  const [inspectLoading, setInspectLoading] = useState(false);
  const [inspectError, setInspectError] = useState("");

  // Custom path inspect (subtab)
  const [customPth, setCustomPth] = useWorkspaceState("page:models:customPth", "");
  const [customMeta, setCustomMeta] = useWorkspaceState<ModelMetadata | null>("page:models:customMeta", null);
  const [customLoading, setCustomLoading] = useState(false);
  const [customError, setCustomError] = useState("");

  // Export (trained artifacts in training/ or legacy logs/)
  const [expModels, setExpModels] = useWorkspaceState<string[]>("page:models:expModels", []);
  const [expIndexes, setExpIndexes] = useWorkspaceState<string[]>("page:models:expIndexes", []);
  const [expModel, setExpModel] = useWorkspaceState("page:models:expModel", "");
  const [expIndex, setExpIndex] = useWorkspaceState("page:models:expIndex", "");
  const [expLoading, setExpLoading] = useState(false);

  const loadLibrary = useCallback(
    async (force = false) => {
      setLoading(true);
      setError("");
      try {
        const res = await apiGet<{ models: ModelItem[] }>("/api/models/library", { force });
        setModels(res.models || []);
      } catch (e) {
        setError(errMsg(e));
      } finally {
        setLoading(false);
      }
    },
    [setModels],
  );

  const loadExports = useCallback(async () => {
    setExpLoading(true);
    try {
      const e = await apiGet<{ models: string[]; indexes: string[] }>("/api/train/exports");
      setExpModels(e.models || []);
      setExpIndexes(e.indexes || []);
      setExpModel((prev) => prev || e.models?.[0] || "");
      setExpIndex((prev) => prev || e.indexes?.[0] || "");
    } catch (e) {
      setError(errMsg(e));
    } finally {
      setExpLoading(false);
    }
  }, [setExpIndexes, setExpModels, setExpModel, setExpIndex]);

  useEffect(() => {
    if (section === "library") {
      loadLibrary();
    }
    if (section === "export") {
      loadExports();
    }
  }, [section, loadLibrary, loadExports]);

  async function openInspect(item: ModelItem) {
    setInspectModal(item);
    setInspectMeta(null);
    setInspectError("");
    setInspectLoading(true);
    try {
      const res = await apiSend<{ ok: boolean; metadata: ModelMetadata }>("/api/models/inspect", "POST", {
        pthPath: item.pthPath,
      });
      setInspectMeta(res.metadata);
    } catch (e) {
      setInspectError(errMsg(e));
    } finally {
      setInspectLoading(false);
    }
  }

  // A folder can hold several checkpoints from one training run. Delete only
  // the selected files so removing one checkpoint never clears its siblings.
  function deleteKey(m: ModelItem): string {
    return m.pthPath;
  }

  async function confirmDelete() {
    if (deleteTargets.length === 0 || deleting) return;
    setDeleting(true);
    const seen = new Set<string>();
    const queue = deleteTargets.filter((m) => {
      const key = deleteKey(m);
      if (seen.has(key)) return false;
      seen.add(key);
      return true;
    });
    const failed: string[] = [];
    const deletedKeys = new Set<string>();
    for (const m of queue) {
      const key = deleteKey(m);
      try {
        await apiSend(`/api/models/${encodeURIComponent(key)}`, "DELETE");
        deletedKeys.add(key);
      } catch {
        failed.push(m.name);
      }
    }
    setDeleteTargets([]);
    setSelected((prev) => {
      const next = new Set(prev);
      for (const m of deleteTargets) {
        if (deletedKeys.has(deleteKey(m))) next.delete(m.id);
      }
      return next;
    });
    setDeleting(false);
    if (failed.length > 0) setError(`${t("Could not delete:")} ${failed.join(", ")}`);
    await loadLibrary();
  }

  async function downloadExport(file: string) {
    if (!file) return;
    const source = `/api/train/export-file?file=${encodeURIComponent(file)}`;
    const fileName = file.split(/[\\/]/).pop() || "export";
    notifyDownload(fileName, source, t);
    try {
      const r = await fetch(source);
      if (!r.ok) throw new Error((await r.json().catch(() => ({})))?.error || t("Download failed"));
      const blob = await r.blob();
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = fileName;
      document.body.appendChild(a);
      a.click();
      a.remove();
      // Revoking in the same tick cancels the download in Firefox and Safari.
      setTimeout(() => URL.revokeObjectURL(url), 1000);
    } catch (e) {
      setError(errMsg(e));
    }
  }

  function openInInference(item: ModelItem) {
    const url = `/inference?model=${encodeURIComponent(item.pthPath)}${
      item.indexPath ? `&index=${encodeURIComponent(item.indexPath)}` : ""
    }`;
    router.push(url);
  }

  async function inspectCustom() {
    if (!customPth.trim()) {
      setCustomError(t("Please enter or select a .pth model path."));
      return;
    }
    setCustomError("");
    setCustomLoading(true);
    setCustomMeta(null);
    try {
      const res = await apiSend<{ ok: boolean; metadata: ModelMetadata }>("/api/models/inspect", "POST", {
        pthPath: customPth.trim(),
      });
      setCustomMeta(res.metadata);
    } catch (e) {
      setCustomError(errMsg(e));
    } finally {
      setCustomLoading(false);
    }
  }

  const groups = useMemo(() => groupModels(models), [models]);
  const filteredGroups = useMemo(() => {
    const query = search.trim().toLowerCase();
    if (!query) return groups;
    return groups.filter(
      (group) =>
        group.title.toLowerCase().includes(query) ||
        group.folder.toLowerCase().includes(query) ||
        group.models.some(
          (m) => m.name.toLowerCase().includes(query) || m.pthPath.toLowerCase().includes(query),
        ),
    );
  }, [groups, search]);
  const filteredModels = useMemo(() => filteredGroups.flatMap((group) => group.models), [filteredGroups]);
  const pages = Math.ceil(filteredGroups.length / libraryPageSize);
  const currentPage = Math.min(libraryPage, Math.max(0, pages - 1));
  const offset = currentPage * libraryPageSize;
  const visibleGroups = filteredGroups.slice(offset, offset + libraryPageSize);

  const selectedCount = selected.size;
  const allFilteredSelected = filteredModels.length > 0 && filteredModels.every((m) => selected.has(m.id));

  function updateSearch(value: string) {
    setSearch(value);
    setLibraryPage(0);
  }

  function activeCheckpoint(group: ModelGroup): ModelItem {
    return group.models.find((m) => m.id === checkpointSelection[group.key]) ?? group.models[0];
  }

  function chooseCheckpoint(group: ModelGroup, id: string) {
    setCheckpointSelection((prev) => ({ ...prev, [group.key]: id }));
  }

  function toggleGroup(group: ModelGroup) {
    const allSelected = group.models.every((m) => selected.has(m.id));
    setSelected((prev) => {
      const next = new Set(prev);
      for (const m of group.models) {
        if (allSelected) next.delete(m.id);
        else next.add(m.id);
      }
      return next;
    });
  }

  function toggleSelectAllFiltered() {
    if (allFilteredSelected) {
      setSelected((prev) => {
        const next = new Set(prev);
        for (const m of filteredModels) next.delete(m.id);
        return next;
      });
    } else {
      setSelected((prev) => {
        const next = new Set(prev);
        for (const m of filteredModels) next.add(m.id);
        return next;
      });
    }
  }

  return (
    <div className="w-full max-w-[1920px] mx-auto page-stack">
      <PageHeader
        title={t("Voice Models")}
        description={t(
          "Manage your voice model collection, inspect checkpoint metadata, and blend or download weights.",
        )}
      />
      <div className="flex min-w-0 [--segment-width:13.5rem] [--segment-column:12.5rem]">
        <SegmentedControl
          value={section}
          onChange={setSection}
          ariaLabel={t("Model sections")}
          tabPanels
          options={[
            { value: "library", label: t("Model Library"), icon: Database },
            { value: "download", label: t("Download Models"), icon: Download },
            { value: "blend", label: t("Voice Blender"), icon: Layers },
            { value: "inspect", label: t("Inspect Model"), icon: Info },
            { value: "export", label: t("Export"), icon: FileDown },
          ]}
        />
      </div>

      {error && (
        <div
          role="alert"
          aria-live="assertive"
          className="mb-4 p-3 rounded-lg border border-[var(--err)] text-[var(--err)] bg-[color-mix(in_srgb,var(--err)_10%,transparent)]"
        >
          {error}
        </div>
      )}

      {/* 1. MODEL LIBRARY VIEW */}
      {section === "library" && (
        <div id="panel-library" role="tabpanel" aria-labelledby="tab-library" className="space-y-4">
          <div className="grid gap-3 rounded-[var(--radius-card)] border border-[var(--border)] bg-[var(--surface)] p-3">
            <div className="grid items-center gap-3 sm:grid-cols-[minmax(0,1fr)_auto]">
              <div className="flex min-w-0 items-center gap-3">
                <div className="relative flex min-w-0 flex-1 items-center gap-2">
                  <Search
                    size={15}
                    className="pointer-events-none absolute start-3 text-[var(--muted)]"
                    aria-hidden="true"
                  />
                  <input
                    type="text"
                    placeholder={t("Search models by name or folder…")}
                    aria-label={t("Search models by name or folder")}
                    value={search}
                    onChange={(e) => updateSearch(e.target.value)}
                    className="min-w-0 w-full ps-9!"
                  />
                  {search && (
                    <IconButton
                      icon={<X size={14} />}
                      label={t("Clear search")}
                      onClick={() => updateSearch("")}
                    />
                  )}
                </div>
                <label className="flex items-center gap-2 text-xs text-neutral-400 cursor-pointer select-none shrink-0">
                  <input
                    type="checkbox"
                    checked={allFilteredSelected}
                    ref={(el) => {
                      if (el) el.indeterminate = !allFilteredSelected && selectedCount > 0;
                    }}
                    onChange={toggleSelectAllFiltered}
                    disabled={filteredModels.length === 0}
                    aria-label={t("Select all models")}
                  />
                  <span>{t("All")}</span>
                </label>
              </div>
              <div className="flex min-w-0 items-center justify-end gap-2">
                <Button onClick={() => setSection("download")} icon={<Download />}>
                  {t("Get Models")}
                </Button>
                <IconButton
                  label={t("Refresh models and indexes")}
                  onClick={() => void loadLibrary(true)}
                  disabled={loading}
                  icon={<RefreshCw className={loading ? "animate-spin" : undefined} />}
                />
              </div>
            </div>
            {selectedCount > 0 && (
              <div className="flex flex-wrap items-center justify-between gap-3 border-t border-[var(--border)] pt-3">
                <span className="text-xs text-[var(--text)] font-medium tabular-nums" role="status">
                  {selectedCount} {t("selected")}
                </span>
                <div className="flex min-w-0 max-w-full items-center gap-2">
                  <Button
                    variant="danger"
                    onClick={() => setDeleteTargets(models.filter((m) => selected.has(m.id)))}
                    icon={<Trash2 size={13} />}
                  >
                    {t("Delete selected")}
                  </Button>
                  <IconButton
                    icon={<X size={13} />}
                    label={t("Clear selection")}
                    onClick={() => setSelected(new Set())}
                  />
                </div>
              </div>
            )}
          </div>

          {pages > 1 && (
            <div className="pagination-actions ms-auto">
              <Button
                variant="ghost"
                disabled={currentPage === 0}
                onClick={() => setLibraryPage(currentPage - 1)}
              >
                {t("Previous")}
              </Button>
              <span className="field-help" role="status">
                {currentPage + 1} / {pages}
              </span>
              <Button
                variant="ghost"
                disabled={currentPage === pages - 1}
                onClick={() => setLibraryPage(currentPage + 1)}
              >
                {t("Next")}
              </Button>
            </div>
          )}

          {/* Model Cards Grid */}
          {filteredGroups.length === 0 ? (
            <Card>
              <EmptyState
                icon={<Database size={40} />}
                title={t("No voice models found")}
                description={
                  search
                    ? t("No models match your search.")
                    : t(
                        "Your models library is currently empty. Download community weights or train and publish your own voice model to get started.",
                      )
                }
                action={
                  <div className="action-row mx-auto">
                    <Button onClick={() => setSection("download")} icon={<Download size={16} />}>
                      {t("Download a Model")}
                    </Button>
                    <Button href="/train" variant="ghost">
                      {t("Train New Model")}
                    </Button>
                  </div>
                }
              />
            </Card>
          ) : (
            <div className="grid grid-cols-1 sm:grid-cols-2 xl:grid-cols-3 2xl:grid-cols-4 min-[1800px]:grid-cols-5 card-grid items-stretch">
              {visibleGroups.map((group, groupIndex) => {
                const current = activeCheckpoint(group);
                const selectedInGroup = group.models.filter((m) => selected.has(m.id)).length;
                const isSelected = selectedInGroup === group.models.length;
                const selectId = `checkpoint-select-${offset + groupIndex}`;
                return (
                  // biome-ignore lint/a11y/useKeyWithClickEvents lint/a11y/noStaticElementInteractions: card click toggles selection; the checkbox inside is the keyboard control
                  <div
                    key={group.key}
                    onClick={() => toggleGroup(group)}
                    className={`card m-0 min-w-0 h-full transition-colors flex flex-col gap-4 cursor-pointer ${
                      isSelected ? "!border-[var(--focus-border)]" : "hover:!border-[var(--focus-border)]"
                    }`}
                  >
                    <div>
                      {/* Header: Select, Title & Folder */}
                      <div className="flex min-w-0 items-center gap-2 mb-3">
                        <input
                          type="checkbox"
                          checked={isSelected}
                          ref={(el) => {
                            if (el) el.indeterminate = selectedInGroup > 0 && !isSelected;
                          }}
                          onChange={() => toggleGroup(group)}
                          onClick={(e) => e.stopPropagation()}
                          aria-label={`${t("Select model")} ${group.title}`}
                          className="m-0 shrink-0 cursor-pointer"
                        />
                        <h3
                          className="font-semibold text-white text-base truncate m-0 flex-1 min-w-0"
                          title={group.title}
                        >
                          {group.title}
                        </h3>
                        <span className="text-xs px-2 py-0.5 rounded bg-white/10 text-neutral-300 flex items-center gap-1 shrink-0 min-w-0 max-w-[42%]">
                          <Folder size={12} className="shrink-0" />
                          <span className="truncate">{group.folder}</span>
                        </span>
                      </div>

                      {/* Checkpoint picker for folders with multiple training saves */}
                      {group.models.length > 1 && (
                        // biome-ignore lint/a11y/useKeyWithClickEvents lint/a11y/noStaticElementInteractions: bubbling guard only, no interaction
                        <div className="mb-3" onClick={(e) => e.stopPropagation()}>
                          <div className="flex items-center justify-between gap-2 mb-1">
                            <label htmlFor={selectId} className="text-xs font-medium text-neutral-400">
                              {t("Checkpoint")}
                            </label>
                            <span className="text-[11px] text-neutral-500 tabular-nums">
                              {t("{count} checkpoints", { count: group.models.length })} ·{" "}
                              {formatBytes(group.totalSize)}
                            </span>
                          </div>
                          <CustomSelect
                            id={selectId}
                            value={current.id}
                            onChange={(e) => chooseCheckpoint(group, e.target.value)}
                            className="w-full"
                          >
                            {group.models.map((m) => (
                              <option key={m.id} value={m.id}>
                                {checkpointLabel(m, t)}
                              </option>
                            ))}
                          </CustomSelect>
                        </div>
                      )}

                      {/* Stats & Index status */}
                      <div className="grid gap-1.5 text-xs text-[var(--muted)] mt-3">
                        <div className="flex justify-between">
                          <span>{t("Weights (.pth):")}</span>
                          <span className="text-neutral-200 tabular-nums">
                            {formatBytes(current.pthSize)}
                          </span>
                        </div>
                        <div className="flex justify-between items-center">
                          <span>{t("Feature Index:")}</span>
                          {current.indexPath ? (
                            <span className="text-neutral-200 flex items-center gap-1">
                              <FileCheck size={12} />
                              <span>{formatBytes(current.indexSize || 0)}</span>
                            </span>
                          ) : (
                            <span className="text-neutral-500 flex items-center gap-1">
                              <FileX size={12} />
                              <span>{t("None")}</span>
                            </span>
                          )}
                        </div>
                        <div className="flex justify-between text-neutral-500">
                          <span>{t("Modified:")}</span>
                          <span>{new Date(group.modifiedAt).toLocaleDateString()}</span>
                        </div>
                      </div>
                    </div>

                    {/* Actions Footer (clicks here don't toggle selection) */}
                    {/* biome-ignore lint/a11y/useKeyWithClickEvents lint/a11y/noStaticElementInteractions: bubbling guard only, no interaction */}
                    <div
                      className="model-card-actions mt-auto border-t border-[var(--border)]"
                      onClick={(e) => e.stopPropagation()}
                    >
                      <div className="action-row [--action-column:5.5rem]">
                        <Button onClick={() => openInInference(current)} icon={<Sparkles size={13} />}>
                          {t("Use")}
                        </Button>

                        <Button
                          variant="ghost"
                          onClick={() => openInspect(current)}
                          title={t("View checkpoint metadata")}
                          aria-label={`${t("Inspect model metadata for")} ${current.name}`}
                          icon={<Info size={13} aria-hidden="true" />}
                        >
                          {t("Inspect")}
                        </Button>
                      </div>
                      <IconButton
                        variant="danger"
                        icon={<Trash2 size={13} aria-hidden="true" />}
                        label={`${t("Delete checkpoint")} ${current.name}`}
                        onClick={() => setDeleteTargets([current])}
                      />
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      )}

      {/* 2. DOWNLOAD PANEL */}
      {section === "download" && (
        <div id="panel-download" role="tabpanel" aria-labelledby="tab-download">
          <DownloadPanel />
        </div>
      )}

      {/* 3. VOICE BLENDER PANEL */}
      {section === "blend" && (
        <div id="panel-blend" role="tabpanel" aria-labelledby="tab-blend">
          <BlenderPanel />
        </div>
      )}

      {/* 4. INSPECT CUSTOM PATH */}
      {section === "inspect" && (
        <div id="panel-inspect" role="tabpanel" aria-labelledby="tab-inspect" className="space-y-4">
          <Card>
            <CardHeader
              icon={<Info size={18} />}
              title={t("Inspect Model File")}
              description={t(
                "Enter any repository-relative or absolute path to a .pth checkpoint to read its architecture and training parameters.",
              )}
            />
            <div className="grid max-w-xl gap-2">
              <label htmlFor="custom-pth-input" className="sr-only">
                {t("Path to .pth checkpoint")}
              </label>
              <div className="form-action-row">
                <input
                  id="custom-pth-input"
                  type="text"
                  value={customPth}
                  onChange={(e) => setCustomPth(e.target.value)}
                  placeholder="models/my-model/my-model.pth"
                  className="min-w-0 h-[var(--action-height)]"
                  aria-describedby={`${"custom-pth-input"}-help`}
                />
                <Button onClick={inspectCustom} icon={<Info size={16} />}>
                  {t("Inspect File")}
                </Button>
              </div>
              <SettingHelp text={t(SETTING_HELP.modelInspect)} controlId="custom-pth-input" />
            </div>
          </Card>
          <ModelInfoCard
            metadata={customMeta}
            loading={customLoading}
            error={customError}
            pthPath={customPth}
          />
        </div>
      )}

      {/* 5. EXPORT TRAINED ARTIFACTS */}
      {section === "export" && (
        <div id="panel-export" role="tabpanel" aria-labelledby="tab-export" className="space-y-4">
          <Card>
            <CardHeader
              icon={<FileDown size={18} />}
              title={t("Export Model")}
              description={t(
                "Download a trained .pth checkpoint and its .index file from your training runs.",
              )}
              action={
                <Button
                  variant="ghost"
                  onClick={loadExports}
                  disabled={expLoading}
                  icon={<RefreshCw size={14} className={expLoading ? "animate-spin" : ""} />}
                >
                  {t("Refresh")}
                </Button>
              }
            />
            <div className="grid2">
              <div>
                <label htmlFor="models-exp-model">{t("Model (.pth)")}</label>
                <CustomSelect
                  id="models-exp-model"
                  value={expModel}
                  onChange={(e) => setExpModel(e.target.value)}
                  className="w-full mt-1"
                  description={t(SETTING_HELP.modelExport)}
                >
                  <option value="">—</option>
                  {expModels.map((m) => (
                    <option key={m} value={m}>
                      {m}
                    </option>
                  ))}
                </CustomSelect>
              </div>
              <div>
                <label htmlFor="models-exp-index">{t("Index (.index)")}</label>
                <CustomSelect
                  id="models-exp-index"
                  value={expIndex}
                  onChange={(e) => setExpIndex(e.target.value)}
                  className="w-full mt-1"
                  description={t(SETTING_HELP.indexExport)}
                >
                  <option value="">—</option>
                  {expIndexes.map((m) => (
                    <option key={m} value={m}>
                      {m}
                    </option>
                  ))}
                </CustomSelect>
              </div>
            </div>
            <div className="action-row mt-4">
              <Button variant="ghost" onClick={() => downloadExport(expModel)} disabled={!expModel}>
                {t("Download .pth")}
              </Button>
              <Button variant="ghost" onClick={() => downloadExport(expIndex)} disabled={!expIndex}>
                {t("Download .index")}
              </Button>
            </div>
          </Card>
        </div>
      )}

      {/* INSPECT METADATA MODAL */}
      <Modal
        isOpen={!!inspectModal}
        onClose={() => setInspectModal(null)}
        title={inspectModal?.name || t("Model Metadata")}
        icon={<Info size={18} className="text-white" />}
      >
        {inspectLoading && <p className="muted text-sm">{t("Reading model checkpoint…")}</p>}
        {inspectError && (
          <div
            role="alert"
            aria-live="assertive"
            className="p-3 rounded-lg border border-[var(--err)] text-[var(--err)] bg-[color-mix(in_srgb,var(--err)_10%,transparent)]"
          >
            {inspectError}
          </div>
        )}

        {inspectMeta &&
          (() => {
            const formatMeta = (val?: string | null, fallback = t("None")) => {
              if (!val || val === "None" || val === "none") return fallback;
              return val;
            };
            return (
              <div className="grid grid-cols-2 gap-3 text-sm">
                <div className="bg-black/30 p-2.5 rounded-lg border border-white/5">
                  <span className="text-neutral-400 text-xs block">{t("Model Name")}</span>
                  <span className="font-medium text-white">{formatMeta(inspectMeta.model_name)}</span>
                </div>
                <div className="bg-black/30 p-2.5 rounded-lg border border-white/5">
                  <span className="text-neutral-400 text-xs block">{t("Author")}</span>
                  <span className="font-medium text-white">
                    {formatMeta(inspectMeta.author, t("Anonymous"))}
                  </span>
                </div>
                <div className="bg-black/30 p-2.5 rounded-lg border border-white/5">
                  <span className="text-neutral-400 text-xs block">{t("Epochs")}</span>
                  <span className="font-medium text-white">{formatMeta(inspectMeta.epochs)}</span>
                </div>
                <div className="bg-black/30 p-2.5 rounded-lg border border-white/5">
                  <span className="text-neutral-400 text-xs block">{t("Training Steps")}</span>
                  <span className="font-medium text-white">{formatMeta(inspectMeta.step)}</span>
                </div>
                <div className="bg-black/30 p-2.5 rounded-lg border border-white/5">
                  <span className="text-neutral-400 text-xs block">{t("Sampling Rate")}</span>
                  <span className="font-medium text-white">{formatMeta(inspectMeta.sr)}</span>
                </div>
                <div className="bg-black/30 p-2.5 rounded-lg border border-white/5">
                  <span className="text-neutral-400 text-xs block">{t("Pitch Guidance (F0)")}</span>
                  <span className="font-medium text-white">
                    {inspectMeta.f0 === "1" ? t("Yes") : formatMeta(inspectMeta.f0)}
                  </span>
                </div>
                <div className="bg-black/30 p-2.5 rounded-lg border border-white/5">
                  <span className="text-neutral-400 text-xs block">{t("Vocoder")}</span>
                  <span className="font-medium text-white">
                    {formatMeta(inspectMeta.vocoder, "HiFi-GAN")}
                  </span>
                </div>
                <div className="bg-black/30 p-2.5 rounded-lg border border-white/5">
                  <span className="text-neutral-400 text-xs block">{t("Embedder Model")}</span>
                  <span className="font-medium text-white">
                    {formatMeta(inspectMeta.embedder_model, "contentvec")}
                  </span>
                </div>
                <div className="col-span-2 bg-black/30 p-2.5 rounded-lg border border-white/5">
                  <span className="text-neutral-400 text-xs block">{t("Creation Date")}</span>
                  <span className="font-medium text-white">
                    {formatMeta(inspectMeta.creation_date, t("Unknown"))}
                  </span>
                </div>
              </div>
            );
          })()}

        <div className="modal-footer mt-4">
          <Button variant="ghost" onClick={() => setInspectModal(null)}>
            {t("Cancel")}
          </Button>
          <Button
            onClick={() => {
              const m = inspectModal;
              setInspectModal(null);
              if (m) openInInference(m);
            }}
          >
            {t("Use in Inference")}
          </Button>
        </div>
      </Modal>

      {/* DELETE CONFIRMATION MODAL (single or bulk) */}
      <Modal
        isOpen={deleteTargets.length > 0}
        onClose={() => setDeleteTargets([])}
        title={deleteTargets.length > 1 ? t("Delete Models?") : t("Delete Model?")}
        size="sm"
        danger
      >
        {deleteTargets.length > 1 ? (
          <div className="space-y-3">
            <p className="text-sm text-neutral-300 m-0">
              {t("Permanently delete these models from disk? Their .pth and .index files will be removed.")}
            </p>
            <ul className="m-0 p-0 list-none space-y-1.5 max-h-44 overflow-y-auto">
              {deleteTargets.map((m) => (
                <li
                  key={m.id}
                  className="text-xs text-neutral-200 px-2.5 py-1.5 rounded-lg bg-black/30 border border-white/5 truncate"
                  title={m.name}
                >
                  {m.name}
                </li>
              ))}
            </ul>
          </div>
        ) : (
          <p className="text-sm text-neutral-300">
            {t("Are you sure you want to permanently delete")} <strong>{deleteTargets[0]?.name}</strong>{" "}
            {t("from disk? This will remove its .pth and .index files.")}
          </p>
        )}
        <div className="modal-footer mt-4">
          <Button variant="ghost" onClick={() => setDeleteTargets([])} disabled={deleting}>
            {t("Cancel")}
          </Button>
          <Button variant="danger" onClick={confirmDelete} loading={deleting}>
            {deleting
              ? t("Deleting…")
              : deleteTargets.length > 1
                ? `${t("Delete Models")} (${deleteTargets.length})`
                : t("Delete Model")}
          </Button>
        </div>
      </Modal>
    </div>
  );
}
