"use client";

import type React from "react";
import { useI18n } from "@/lib/i18n";
import { SETTING_HELP } from "@/lib/setting-help";
import CustomSelect from "./CustomSelect";

/** Pitch extraction algorithms (mirrors the backend F0_METHODS validation). */
export const F0_METHODS = ["auto", "rmvpe", "hspe", "hspe-fast", "fcpe", "swift", "crepe"];

/** Explicit pitch extractors supported by the realtime streaming pipeline. */
export const REALTIME_F0_METHODS: string[] = ["rmvpe", "hspe", "hspe-fast", "fcpe", "swift", "crepe"];

/** Speaker embedding models (mirrors the backend EMBEDDER_MODELS validation). */
export const EMBEDDER_MODELS = [
  "contentvec",
  "spin",
  "spin-v2",
  "chinese-hubert-base",
  "japanese-hubert-base",
  "korean-hubert-base",
  "custom",
];

interface MethodSelectProps {
  /** Selected value */
  value: string;
  /** Called with the new value */
  onChange: (value: string) => void;
  /** Label rendered above the dropdown */
  label: React.ReactNode;
  /** DOM id for the label/control pair */
  id?: string;
  /** Option list override (defaults to the full list) */
  methods?: string[];
  /** Disable the control */
  disabled?: boolean;
  /** Extra CSS classes for the dropdown */
  className?: string;
}

/** Shared pitch-extraction dropdown used by inference, TTS and realtime. */
export function PitchMethodSelect({
  value,
  onChange,
  label,
  id = "pitch-method-select",
  methods = F0_METHODS,
  disabled = false,
  className = "w-full mt-1",
}: MethodSelectProps) {
  const { t } = useI18n();
  return (
    <div>
      <label htmlFor={id} className="text-xs font-medium text-neutral-300">
        {label}
      </label>
      <CustomSelect
        id={id}
        value={value}
        onValueChange={onChange}
        disabled={disabled}
        className={className}
        description={t(SETTING_HELP.pitchMethod)}
      >
        {methods.map((m) => (
          <option key={m} value={m}>
            {m}
          </option>
        ))}
      </CustomSelect>
    </div>
  );
}

/** Shared embedder-model dropdown used by inference, TTS and realtime. */
export function EmbedderSelect({
  value,
  onChange,
  label,
  id = "embedder-model-select",
  methods = EMBEDDER_MODELS,
  disabled = false,
  className = "w-full mt-1",
}: MethodSelectProps) {
  const { t } = useI18n();
  return (
    <div>
      <label htmlFor={id} className="text-xs font-medium text-neutral-300">
        {label}
      </label>
      <CustomSelect
        id={id}
        value={value}
        onValueChange={onChange}
        disabled={disabled}
        className={className}
        description={t(SETTING_HELP.embedder)}
      >
        {methods.map((m) => (
          <option key={m} value={m}>
            {m}
          </option>
        ))}
      </CustomSelect>
    </div>
  );
}
