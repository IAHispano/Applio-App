"use client";
import { useRouter } from "next/navigation";
import { useEffect, useRef, useState } from "react";
import { refreshObservedModels } from "@/lib/api";
import { hasRemoteBridgeSessionHint, useRemoteBridge } from "@/lib/bridge-mode";
import { useI18n } from "@/lib/i18n";
import { setJobActivitySnapshot, upsertJobActivity } from "@/lib/job-activity-store";
import { type JobActivity, JobNotificationTracker } from "@/lib/job-notifications";
import { jobHref, normalizeJobHref } from "@/lib/job-url";
import { SUPPORT_URL, supportReminderDue } from "@/lib/support";
import { toast } from "@/lib/toast";

interface DesktopNotifications {
  showJobNotification?: (value: {
    id: string;
    title: string;
    body: string;
    href: string;
  }) => Promise<boolean>;
  onJobOpen?: (listener: (href: string) => void) => () => void;
}

export default function JobNotifications() {
  const { remote } = useRemoteBridge();
  const pollOnly = remote || hasRemoteBridgeSessionHint();
  const { t } = useI18n();
  const router = useRouter();
  const [tracker] = useState(() => new JobNotificationTracker());
  const activityTag = useRef<string | null>(null);
  const latest = useRef({ t, router });
  latest.current = { t, router };
  useEffect(() => {
    let disposed = false;
    let stream: EventSource | undefined;
    let polling: ReturnType<typeof setTimeout> | undefined;
    let supportTimer: ReturnType<typeof setTimeout> | undefined;
    const controller = new AbortController();
    const bridge = (window as unknown as { applio?: DesktopNotifications }).applio;
    const unsubscribe = bridge?.onJobOpen?.((href) => latest.current.router.push(normalizeJobHref(href)));
    const announce = ({ job, terminal }: { job: JobActivity; terminal: boolean }) => {
      const { t } = latest.current;
      window.dispatchEvent(new Event("applio:job-state"));
      if (terminal && ["train", "download", "other"].includes(job.type)) {
        refreshObservedModels();
      }
      const href = jobHref(job.id);
      const title = t(job.label);
      const body = job.stopped
        ? t("Stopped.")
        : job.status === "error"
          ? t("Failed. Open the job for details.")
          : terminal
            ? t("Completed successfully.")
            : t("Started. You can keep using Applio.");
      // Active and queued progress lives persistently in the global top toolbar.
      // Reserve transient toast banners for completed, stopped, or failed work.
      if (terminal) {
        toast(body, job.stopped ? "info" : job.status === "error" ? "error" : "success", {
          id: `job-${job.id}`,
          title,
          duration: job.status === "error" ? 10000 : 6000,
          action: { label: t("View job"), href },
        });
      }
      if (terminal) {
        try {
          if (bridge?.showJobNotification)
            void bridge.showJobNotification({ id: job.id, title, body, href }).catch(() => {});
          else if ("Notification" in window && Notification.permission === "granted") {
            const notification = new Notification(title, { body, tag: `job-${job.id}` });
            notification.onclick = () => {
              window.focus();
              latest.current.router.push(href);
              notification.close();
            };
          }
        } catch {
          /* OS notification availability must not interrupt job feedback */
        }
        let remind = false;
        try {
          remind = job.status === "done" && !supportTimer && supportReminderDue(localStorage);
        } catch {
          /* storage may be disabled */
        }
        if (remind) {
          supportTimer = setTimeout(() => {
            if (disposed) return;
            const { t } = latest.current;
            toast(t("Enjoying Applio? Your support helps us keep it free."), "info", {
              id: "support-reminder",
              duration: 9000,
              action: { label: t("Support us"), href: SUPPORT_URL },
            });
          }, 12000);
        }
      }
    };
    const snapshot = (jobs: JobActivity[]) => {
      setJobActivitySnapshot(jobs);
      for (const event of tracker.snapshot(jobs)) announce(event);
    };
    const updateSingle = (job: JobActivity) => {
      upsertJobActivity(job);
      for (const update of tracker.update(job)) announce(update);
    };
    const poll = async () => {
      try {
        const response = await fetch("/api/jobs/activity", {
          cache: "no-store",
          headers: activityTag.current ? { "If-None-Match": activityTag.current } : undefined,
          signal: controller.signal,
        });
        if (response.ok) {
          const data = (await response.json()) as { jobs: JobActivity[] };
          if (!disposed) {
            snapshot(data.jobs);
            activityTag.current = response.headers.get("etag");
          }
        }
      } catch {
        /* retry without spamming connection errors */
      }
      if (!disposed && (!stream || stream.readyState !== EventSource.OPEN)) polling = setTimeout(poll, 2000);
    };
    if (!pollOnly && typeof EventSource !== "undefined") {
      stream = new EventSource("/api/jobs/events");
      stream.onmessage = (event) => {
        try {
          const data = JSON.parse(event.data) as { jobs?: JobActivity[]; job?: JobActivity };
          if (data.jobs) snapshot(data.jobs);
          else if (data.job) updateSingle(data.job);
        } catch {
          /* ignore malformed stream messages */
        }
      };
      stream.onopen = () => {
        clearTimeout(polling);
        polling = undefined;
      };
      stream.onerror = () => {
        if (!polling) polling = setTimeout(poll, 2000);
      };
    } else void poll();
    return () => {
      disposed = true;
      controller.abort();
      stream?.close();
      clearTimeout(polling);
      clearTimeout(supportTimer);
      unsubscribe?.();
    };
  }, [tracker, pollOnly]);
  return null;
}
