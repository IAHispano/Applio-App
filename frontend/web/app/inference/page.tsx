"use client";

import { Layers, Music } from "lucide-react";
import dynamic from "next/dynamic";
import { useSearchParams } from "next/navigation";
import { Suspense, useEffect } from "react";
import Loading from "@/app/loading";
import InferenceForm from "@/components/InferenceForm";
import PageHeader from "@/components/layout/PageHeader";
import PersistentWorkspace from "@/components/layout/PersistentWorkspace";
import SegmentedControl from "@/components/ui/SegmentedControl";
import { useI18n } from "@/lib/i18n";
import { useWorkspaceState } from "@/lib/workspace-state";

const BatchForm = dynamic(() => import("@/components/BatchForm"), { ssr: false, loading: Loading });

export default function InferencePage() {
  return (
    <Suspense fallback={<Loading />}>
      <InferenceWorkspace />
    </Suspense>
  );
}

function InferenceWorkspace() {
  const searchParams = useSearchParams();
  const linkedModel = searchParams.get("model");
  const linkedIndex = searchParams.get("index");
  const linkedAudio = searchParams.get("audio");
  const [mode, setMode] = useWorkspaceState<"single" | "batch">("page:inference:mode", "single");
  const { t } = useI18n();

  useEffect(() => {
    if (searchParams.get("model") || searchParams.get("audio")) setMode("single");
  }, [searchParams, setMode]);

  return (
    <div className="w-full max-w-[1920px] mx-auto page-stack">
      <PageHeader
        title={t("Convert Audio")}
        description={t("Convert audio files using trained voice models with single and batch processing.")}
      >
        <SegmentedControl
          value={mode}
          onChange={setMode}
          ariaLabel={t("Convert Audio")}
          tabPanels
          options={[
            { value: "single", label: t("Single"), icon: Music },
            { value: "batch", label: t("Batch"), icon: Layers },
          ]}
        />
      </PageHeader>
      <PersistentWorkspace active={mode === "single"}>
        <div id="panel-single" role="tabpanel" aria-labelledby="tab-single">
          <InferenceForm linkedModel={linkedModel} linkedIndex={linkedIndex} linkedAudio={linkedAudio} />
        </div>
      </PersistentWorkspace>
      <PersistentWorkspace active={mode === "batch"}>
        <div id="panel-batch" role="tabpanel" aria-labelledby="tab-batch">
          <BatchForm />
        </div>
      </PersistentWorkspace>
    </div>
  );
}
