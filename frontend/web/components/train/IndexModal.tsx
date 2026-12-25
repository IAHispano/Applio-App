"use client";
import { Database, Play } from "lucide-react";
import type React from "react";
import { Badge, Button, Modal } from "@/components/ui";
import CustomSelect from "@/components/ui/CustomSelect";
import { useI18n } from "@/lib/i18n";
import { SETTING_HELP } from "@/lib/setting-help";

type StepModal = null | "preprocess" | "extract" | "train" | "index";

interface IndexModalProps {
  architecture: "RVC" | "HSVC";
  activeModal: StepModal;
  setActiveModal: React.Dispatch<React.SetStateAction<StepModal>>;
  modelName: string;
  indexAlgo: string;
  setIndexAlgo: React.Dispatch<React.SetStateAction<string>>;
  busy: boolean;
  runIndex: () => Promise<void>;
  activeTraining: boolean;
  uploadsInProgress: number;
}

export default function IndexModal({ controls }: { controls: IndexModalProps }) {
  const { t } = useI18n();
  const {
    architecture,
    activeModal,
    setActiveModal,
    modelName,
    indexAlgo,
    setIndexAlgo,
    busy,
    runIndex,
    activeTraining,
    uploadsInProgress,
  } = controls;
  const isHsvc = architecture === "HSVC";
  return (
    <Modal
      isOpen={activeModal === "index"}
      onClose={() => setActiveModal(null)}
      title={t(isHsvc ? "Step 3 — Embed Native Index" : "Step 4 — Generate Index")}
      description={t(
        isHsvc
          ? "Embeds a compact (~3 MB) pure-tensor index directly inside the HSVC .pth checkpoint. Already done automatically during training."
          : "Re-runnable after training. Improves inference similarity.",
      )}
      size="md"
      icon={<Database size={18} className="text-white" />}
    >
      <div className="modal-context">
        <Badge variant="neutral">{modelName || "…"}</Badge>
        <Badge variant="outline">{isHsvc ? t("Native INT8 (Embedded)") : indexAlgo}</Badge>
      </div>
      {isHsvc ? (
        <p className="text-xs text-[var(--muted)] m-0">
          {t(
            "Clusters prepared HSVC features into 4,096 INT8 prototypes and stores them inside the .pth file — no separate .index file is needed for offline or realtime inference.",
          )}
        </p>
      ) : (
        <div>
          <label htmlFor="modal-index-algo">{t("Index Algorithm")}</label>
          <CustomSelect
            id="modal-index-algo"
            value={indexAlgo}
            onChange={(e) => setIndexAlgo(e.target.value)}
            className="w-full mt-1"
            description={t(SETTING_HELP.indexAlgorithm)}
          >
            {["Auto", "Faiss", "KMeans"].map((s) => (
              <option key={s} value={s}>
                {s}
              </option>
            ))}
          </CustomSelect>
        </div>
      )}
      <div className="modal-footer">
        <Button variant="ghost" onClick={() => setActiveModal(null)}>
          {t("Cancel")}
        </Button>
        <Button
          loading={busy}
          onClick={runIndex}
          icon={<Play size={14} />}
          disabled={busy || activeTraining || uploadsInProgress > 0}
        >
          {busy ? t("Running…") : t(isHsvc ? "Embed Index" : "Generate Index")}
        </Button>
      </div>
    </Modal>
  );
}
