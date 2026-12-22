"use client";

import dynamic from "next/dynamic";
import { usePathname, useRouter } from "next/navigation";
import { useEffect, useRef } from "react";
import Link from "@/components/layout/IntentLink";
import { BottomNav } from "@/components/layout/MobileNav";
import { LAST_WORKSPACE_KEY, MENU, SETUP_OPTIONAL_ROUTES, WORKSPACE_ROUTES } from "@/components/layout/nav";
import PageTransition from "@/components/layout/PageTransition";
import PersistentWorkspace from "@/components/layout/PersistentWorkspace";
import Sidebar from "@/components/layout/Sidebar";
import TopToolbar from "@/components/layout/TopToolbar";
import RealtimeGpuBanner from "@/components/RealtimeGpuBanner";
import RemoteBridgeBanner from "@/components/RemoteBridgeBanner";
import SetupBarrier from "@/components/setup/SetupBarrier";
import { REMOTE_HOST_ROUTES, useRemoteBridge } from "@/lib/bridge-mode";
import { useI18n } from "@/lib/i18n";
import { normalizeJobHref } from "@/lib/job-url";
import { useNavLayout } from "@/lib/nav-layout";
import { useSetup } from "@/lib/setup";
import { workspaceScroll } from "@/lib/workspace-state";

const RealtimeWorkspace = dynamic(() => import("@/components/RealtimeWorkspace"), { ssr: false });

export default function AppShell({ children }: { children: React.ReactNode }) {
  useEffect(() => {
    const visibility = () => {
      document.documentElement.toggleAttribute("data-app-hidden", document.hidden);
    };
    visibility();
    document.addEventListener("visibilitychange", visibility);
    return () => {
      document.removeEventListener("visibilitychange", visibility);
      document.documentElement.removeAttribute("data-app-hidden");
    };
  }, []);
  const pathname = usePathname();
  const router = useRouter();
  const { t } = useI18n();
  const { remote } = useRemoteBridge();
  const mainRef = useRef<HTMLElement>(null);
  const previousPath = useRef(pathname);
  const previousHeading = useRef<HTMLElement | null>(null);
  const scrollRoute = useRef({ path: pathname, top: 0, restoring: false });
  if (scrollRoute.current.path !== pathname) {
    scrollRoute.current = { path: pathname, top: workspaceScroll.get(pathname) ?? 0, restoring: true };
  }
  useEffect(() => {
    const main = mainRef.current;
    if (!main) return;
    const rememberScroll = () => {
      const route = scrollRoute.current;
      if (!route.restoring) workspaceScroll.set(route.path, main.scrollTop);
    };
    main.addEventListener("scroll", rememberScroll, { passive: true });
    return () => main.removeEventListener("scroll", rememberScroll);
  }, []);
  useEffect(() => {
    const main = mainRef.current;
    if (!main) return;
    const navigated = previousPath.current !== pathname;
    previousPath.current = pathname;
    // Next can update the URL before the new page replaces the old heading.
    let restoreFrame = 0;
    const focusPage = () => {
      if (navigated && document.querySelector("dialog[open]")) return;
      const heading = Array.from(main.querySelectorAll("h1")).find((item) => item.getClientRects().length);
      if (!heading || (navigated && heading === previousHeading.current)) return;
      previousHeading.current = heading;
      observer.disconnect();
      if (!navigated) return;
      main.scrollTop = scrollRoute.current.top;
      heading.tabIndex = -1;
      heading.focus({ preventScroll: true });
      // Next's own navigation focus can run after the route commits. Restore
      // once layout settles and ignore its automatic scroll events meanwhile.
      restoreFrame = requestAnimationFrame(() => {
        main.scrollTop = scrollRoute.current.top;
        scrollRoute.current.restoring = false;
      });
    };
    const observer = new MutationObserver(focusPage);
    observer.observe(navigated ? document.body : main, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: ["open", "hidden"],
    });
    const frame = requestAnimationFrame(focusPage);
    return () => {
      cancelAnimationFrame(frame);
      cancelAnimationFrame(restoreFrame);
      observer.disconnect();
    };
  }, [pathname]);
  useEffect(() => {
    const bridge = (
      window as unknown as { applio?: { onNavigate?: (listener: (href: string) => void) => () => void } }
    ).applio;
    return bridge?.onNavigate?.((href) => {
      if (href.startsWith("/") && !href.startsWith("//")) router.push(normalizeJobHref(href));
    });
  }, [router]);
  useEffect(() => {
    if (!WORKSPACE_ROUTES.has(pathname)) return;
    if (remote && REMOTE_HOST_ROUTES.has(pathname)) return;
    try {
      window.localStorage.setItem(LAST_WORKSPACE_KEY, pathname);
    } catch {
      /* ignore unavailable storage */
    }
  }, [pathname, remote]);

  const { isReady, loading } = useSetup();
  const [navLayout] = useNavLayout();
  const useSidebar = navLayout === "sidebar";

  // Keyboard easter egg: Left/Right arrows cycle infinitely through main screens
  // without repeating when held down, and without interfering with inputs/sliders/tabs.
  useEffect(() => {
    if (!isReady && !remote) return;
    const routes = MENU.map((item) => item.to).filter((route) => !remote || !REMOTE_HOST_ROUTES.has(route));
    if (routes.length < 2) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
      if (event.repeat || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
      if (document.querySelector("dialog[open]")) return;
      const target = event.target as HTMLElement | null;
      if (
        target?.closest(
          'input, textarea, select, [contenteditable="true"], [role="slider"], [role="tablist"], [role="radiogroup"], [role="listbox"], [role="combobox"], [role="menu"], audio, video',
        )
      ) {
        return;
      }
      const index = routes.indexOf(pathname);
      if (index === -1) return;
      event.preventDefault();
      const delta = event.key === "ArrowRight" ? 1 : -1;
      const nextRoute = routes[(index + delta + routes.length) % routes.length];
      router.push(nextRoute);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [isReady, pathname, remote, router]);

  const isGuardedRoute = !SETUP_OPTIONAL_ROUTES.has(pathname) && !pathname.startsWith("/jobs/");
  const showBarrier = !isReady && !loading && isGuardedRoute;

  const hostOnly = remote && REMOTE_HOST_ROUTES.has(pathname);
  const hidePage = pathname === "/realtime" && isReady && !remote;
  const fullWidthWorkspace = pathname === "/tensorboard" && !hostOnly && !showBarrier;
  const showNavigation = pathname !== "/setup" && (remote || pathname !== "/" || isReady);
  const workspaceBottomPadding =
    useSidebar && showNavigation
      ? "pb-[calc(7rem+env(safe-area-inset-bottom))]"
      : "pb-[calc(1.25rem+env(safe-area-inset-bottom))]";

  return (
    <div className="flex flex-1 min-h-0 overflow-hidden relative">
      {showNavigation && useSidebar && <Sidebar />}
      <div className="flex-1 flex flex-col min-w-0 min-h-0 relative">
        {showNavigation && !useSidebar && <TopToolbar />}
        <RemoteBridgeBanner />
        {pathname !== "/realtime" && <RealtimeGpuBanner />}
        <main
          id="main-content"
          ref={mainRef}
          tabIndex={-1}
          data-full-width={fullWidthWorkspace ? "true" : undefined}
          className={`flex-1 min-h-0 min-w-0 overflow-y-auto overflow-x-clip [--workspace-gutter:0.875rem] sm:[--workspace-gutter:1.25rem] lg:[--workspace-gutter:1.75rem] 2xl:[--workspace-gutter:2.25rem] outline-none flex flex-col ${
            fullWidthWorkspace
              ? `px-0 pt-0 lg:px-5 lg:py-4 ${workspaceBottomPadding} lg:pb-4`
              : `px-[var(--workspace-gutter)] pt-5 ${workspaceBottomPadding} ${showNavigation ? "lg:pb-6" : ""}`
          }`}
        >
          <div
            hidden={hidePage}
            className={hidePage ? undefined : "flex min-h-full w-full min-w-0 flex-[1_0_auto] flex-col"}
          >
            <PageTransition>
              {hostOnly || (remote && showBarrier) ? (
                <div className="card space-y-3">
                  <h1 className="text-xl font-semibold m-0">{t("Available on your host computer")}</h1>
                  <p className="field-help m-0">
                    {t(
                      "Use Bridge Mode for inference, TTS, audio separation, audio tools, and job history. Manage models, setup, settings, and realtime on your host.",
                    )}
                  </p>
                  <Link href="/inference" className="text-sm underline">
                    {t("Convert Audio")}
                  </Link>
                </div>
              ) : showBarrier ? (
                <SetupBarrier />
              ) : pathname === "/realtime" && loading ? (
                <p className="text-xs text-neutral-400">{t("Loading…")}</p>
              ) : (
                children
              )}
            </PageTransition>
          </div>
          {!remote && (
            <PersistentWorkspace active={pathname === "/realtime" && isReady}>
              <RealtimeWorkspace active={pathname === "/realtime"} />
            </PersistentWorkspace>
          )}
        </main>
        {showNavigation && useSidebar && <BottomNav />}
      </div>
    </div>
  );
}
