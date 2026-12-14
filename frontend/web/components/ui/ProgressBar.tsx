"use client";

import type { ReactNode } from "react";
import { useI18n } from "@/lib/i18n";

interface ProgressBarProps {
  progress?: number | null;
  label?: string;
  showValue?: boolean;
  activity?: ReactNode;
}

/** Unknown progress remains indeterminate; percentages come from measured work. */
export default function ProgressBar({ progress, label, showValue = true, activity }: ProgressBarProps) {
  const { t } = useI18n();
  const percent =
    typeof progress === "number" && Number.isFinite(progress)
      ? Math.max(0, Math.min(100, Math.round(progress)))
      : null;

  return (
    <div className="space-y-1.5">
      {(activity || (percent !== null && showValue)) && (
        <div className="flex items-center justify-between gap-2 min-w-0">
          {activity ? (
            <p className="text-xs text-[var(--muted)] m-0 truncate" role="status" aria-live="polite">
              {activity}
            </p>
          ) : (
            <span />
          )}
          {percent !== null && showValue && (
            <span className="text-[11px] font-mono text-[var(--muted)] tabular-nums shrink-0">
              {percent}%
            </span>
          )}
        </div>
      )}
      {percent === null ? (
        <div className="loader" role="progressbar" aria-label={label ?? t("Execution in progress")}>
          <div className="loaderBar" />
        </div>
      ) : (
        <div
          className="w-full h-1.5 bg-[var(--slider-track)] rounded-full overflow-hidden"
          role="progressbar"
          aria-label={label ?? t("Job progress")}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={percent}
        >
          <div
            className="h-full bg-[var(--accent)] rounded-full transition-[width] duration-300 ease-out"
            style={{ width: `${percent}%` }}
          />
        </div>
      )}
    </div>
  );
}
