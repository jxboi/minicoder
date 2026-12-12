// A mini app's **Share** tab (docs/MINI-APPS-PLAN.md, Phase 5). It starts
// with who should open the link (#396): just me, people on my Wi-Fi, or
// people elsewhere. That picks the address, since the runner serves
// `/apps/<slug>` on 127.0.0.1 unless the user turns on more. Then come the
// steps that audience still needs, **Publish** first. The link, and a QR
// code made here with no network call, appear only once those are done,
// so publishing never looks like the end of sharing with a phone.
import { useEffect, useMemo, useRef, useState } from "react";
import { AlertTriangle, Check, Copy, Download, ExternalLink, Globe, Laptop, Wifi } from "lucide-react";
import clsx from "clsx";
import { api } from "../lib/ipc";
import { errorMessage } from "../lib/errors";
import { eventWhen, eventField, registrationOpen } from "../lib/events";
import { linkWith, qrMatrix, qrPath, qrPng } from "../lib/qr";
import type { AppShare, LinkTest, MiniApp } from "../lib/types";
import { useEvents } from "../store/events";
import { useMiniApps } from "../store/miniApps";
import { useAi } from "../store/ai";
import { useApp } from "../store/app";
import { toast } from "../store/toast";
import { Switch } from "./Triggers";

export type ShareAddress = "local" | "network" | "public";

/** Computes the next index for arrow/Home/End navigation in a radio group (#210). */
export function nextShareAddressIndex(index: number, count: number, key: string): number | null {
  if (count <= 0 || index < 0) return null;
  if (key === "ArrowRight" || key === "ArrowDown") return (index + 1) % count;
  if (key === "ArrowLeft" || key === "ArrowUp") return (index + count - 1) % count;
  if (key === "Home") return 0;
  if (key === "End") return count - 1;
  return null;
}

/** Roving-tabIndex audience picker supporting Left/Right/Up/Down/Home/End
 * (#210). Nothing is picked until the user says who the link is for (#396). */
export function ShareAddressRadioGroupView({
  address,
  onSelect,
}: {
  address: ShareAddress | null;
  onSelect: (next: ShareAddress) => void;
}) {
  const focusable = address ?? ADDRESSES[0].id;
  return (
    <div
      className="grid max-w-[680px] grid-cols-3 gap-2"
      role="radiogroup"
      aria-label="Who should open the link?"
      data-share-audience
      onKeyDown={(e) => {
        const radios = [...e.currentTarget.querySelectorAll<HTMLButtonElement>('[role="radio"]')];
        const index = radios.findIndex((button) => button === e.target);
        const next = nextShareAddressIndex(index, radios.length, e.key);
        if (next === null) return;
        e.preventDefault();
        onSelect(ADDRESSES[next].id);
        radios[next]?.focus();
      }}
    >
      {ADDRESSES.map((a) => (
        <button
          key={a.id}
          type="button"
          role="radio"
          aria-checked={address === a.id}
          aria-describedby={`share-audience-${a.id}`}
          tabIndex={focusable === a.id ? 0 : -1}
          data-active={address === a.id || undefined}
          data-audience={a.id}
          className={clsx(
            "flex flex-col items-start gap-0.5 rounded-lg border px-3 py-2.5 text-left focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-[var(--accent)]",
            address === a.id
              ? "border-[var(--accent)] bg-surface text-text shadow-[0_0_0_1px_var(--accent)]"
              : "border-line text-muted hover:bg-hover hover:text-text",
          )}
          onClick={() => onSelect(a.id)}
        >
          <span className="flex items-center gap-1.5 text-[12.5px] font-medium">
            {a.icon}
            {a.label}
          </span>
          <span id={`share-audience-${a.id}`} className="text-[11.5px] text-subtle">
            {a.hint}
          </span>
        </button>
      ))}
    </div>
  );
}

const ADDRESSES: { id: ShareAddress; label: string; hint: string; icon: React.ReactNode }[] = [
  { id: "local", label: "Just me", hint: "Opens on this computer only", icon: <Laptop size={13} /> },
  { id: "network", label: "People on my Wi-Fi", hint: "Phones and laptops on this network", icon: <Wifi size={13} /> },
  { id: "public", label: "People elsewhere", hint: "Anyone, through your own address", icon: <Globe size={13} /> },
];

/** Who the link is for, as a phrase: "people on your Wi-Fi". */
export const AUDIENCE_PHRASE: Record<ShareAddress, string> = {
  local: "just you",
  network: "people on your Wi-Fi",
  public: "people elsewhere",
};

/** Where the panel remembers who each app's link is for (#396). */
const AUDIENCE_KEY = "minicoder.share.audience";

export function savedAudience(appId: string): ShareAddress | null {
  try {
    const v = JSON.parse(localStorage.getItem(AUDIENCE_KEY) ?? "{}")[appId];
    return v === "local" || v === "network" || v === "public" ? v : null;
  } catch {
    return null;
  }
}

function rememberAudience(appId: string, audience: ShareAddress) {
  try {
    const all = JSON.parse(localStorage.getItem(AUDIENCE_KEY) ?? "{}");
    localStorage.setItem(AUDIENCE_KEY, JSON.stringify({ ...all, [appId]: audience }));
  } catch {
    // Only a convenience.
  }
}

/** The audience Share opens on: the one picked before for this app, else
 * one an address set up already implies. Never "Just me" by default, so a
 * this-computer-only link is shown only when asked for (#396). */
export function initialAudience(
  saved: ShareAddress | null,
  share: Pick<AppShare, "publicUrl" | "networkUrl" | "localNetwork">,
): ShareAddress | null {
  if (saved) return saved;
  if (share.publicUrl) return "public";
  if (share.localNetwork && share.networkUrl) return "network";
  return null;
}

/** What `audience` still needs before its link works: publishing, and for
 * Wi-Fi or elsewhere, the address step. Never turns anything on (#396). */
export function audienceSteps(
  share: Pick<AppShare, "published" | "localNetwork" | "networkUrl" | "publicUrl">,
  audience: ShareAddress,
): { published: boolean; setup: { done: boolean; title: string } | null; left: number } {
  const setup =
    audience === "network"
      ? { done: share.localNetwork && !!share.networkUrl, title: "Let people on your Wi-Fi open it" }
      : audience === "public"
        ? { done: !!share.publicUrl, title: "Give it an address people elsewhere can reach" }
        : null;
  const left = (share.published ? 0 : 1) + (setup && !setup.done ? 1 : 0);
  return { published: share.published, setup, left };
}

/** The toast after Publish: published, plus what is left for the audience. */
export function publishedToast(name: string, audience: ShareAddress | null, setupDone: boolean): string {
  if (audience === "network" && !setupDone) return `${name} is published. One step left before people on your Wi-Fi can open it.`;
  if (audience === "public" && !setupDone) return `${name} is published. One step left before people elsewhere can open it.`;
  return `${name} is published`;
}

/** One numbered step of the audience's checklist, ticked when done. */
function ShareStep({ n, done, title, children, data }: { n: number; done: boolean; title: string; children?: React.ReactNode; data: string }) {
  return (
    <li className="flex gap-3" data-share-step={data} data-done={done || undefined}>
      <span
        className={clsx(
          "mt-0.5 grid size-5 shrink-0 place-items-center rounded-full text-[11px] font-semibold",
          done ? "bg-[var(--success,#16a34a)] text-white" : "border border-line text-muted",
        )}
        aria-hidden
      >
        {done ? <Check size={11} /> : n}
      </span>
      <div className="flex min-w-0 flex-1 flex-col gap-2">
        <span className="text-[13px] font-medium text-text">
          {title}
          <span className="sr-only">{done ? " (done)" : " (to do)"}</span>
        </span>
        {children}
      </div>
    </li>
  );
}

/** Where the panel remembers the network address it last showed a code
 * for, per app, so it can say when a printed code stopped working. */
const SEEN_KEY = "minicoder.share.networkAddress";

function seenAddress(appId: string): string | null {
  try {
    return JSON.parse(localStorage.getItem(SEEN_KEY) ?? "{}")[appId] ?? null;
  } catch {
    return null;
  }
}

function rememberAddress(appId: string, address: string) {
  try {
    const all = JSON.parse(localStorage.getItem(SEEN_KEY) ?? "{}");
    localStorage.setItem(SEEN_KEY, JSON.stringify({ ...all, [appId]: address }));
  } catch {
    // Only a convenience.
  }
}

export type ShareReachability = "off" | "blocked" | "starting" | "ready" | "unpublished";

/** One state for whether the guest page opens, at the point of sharing (#260). */
export function shareReachability(share: Pick<AppShare, "published" | "publishedWebhooks" | "runnerOnline">): ShareReachability {
  if (!share.publishedWebhooks) return share.published ? "blocked" : "off";
  if (!share.published) return "unpublished";
  return share.runnerOnline ? "ready" : "starting";
}

/** Says whether the published page opens now, and how to fix it when the
 * global published-pages setting blocks it. Never turns a setting on (#260). */
export function ShareReachabilityView({
  state,
  onOpenSettings,
  actionRef,
  notReady = false,
  audience = null,
  setupDone = true,
}: {
  state: ShareReachability;
  /** Who the link is for (#396): "ready" says so only when that audience can open it. */
  audience?: ShareAddress | null;
  setupDone?: boolean;
  onOpenSettings: () => void;
  actionRef?: React.Ref<HTMLButtonElement>;
  /** No event is linked yet (#321): the page opens, but guests can't sign up. */
  notReady?: boolean;
}) {
  if (state === "unpublished") return null;
  if (state === "ready") {
    return (
      <li className="flex items-center gap-1.5" data-share-reachability="ready">
        <span
          className={clsx(
            "inline-block h-1.5 w-1.5 shrink-0 rounded-full",
            audience && audience !== "local" && !setupDone ? "bg-[var(--warning,#d97706)]" : "bg-[var(--success,#16a34a)]",
          )}
        />
        {notReady
          ? "The background runner is serving the page, but guests can't sign up until an event is linked."
          : audience && audience !== "local" && !setupDone
            ? `Published: the background runner is serving the page. It isn't open to ${AUDIENCE_PHRASE[audience]} until the next step is done.`
            : audience === "network"
              ? "Ready: people on your Wi-Fi can open it. The background runner is serving the page."
              : audience === "public"
                ? "Ready: the background runner is serving the page at your own address."
                : "Ready to open on this computer: the background runner is serving the page."}
      </li>
    );
  }
  if (state === "starting") {
    return (
      <li className="flex items-center gap-1.5" data-share-reachability="starting">
        <span className="inline-block h-1.5 w-1.5 rounded-full bg-[var(--warning,#d97706)]" />
        <span>
          <span className="font-medium text-text">Not reachable yet.</span> The background runner isn't going yet. It starts on its
          own; until then the link doesn't open.
        </span>
      </li>
    );
  }
  return (
    <li className="flex flex-col items-start gap-1.5 text-[var(--danger)]" data-share-reachability={state}>
      <span className="flex items-start gap-1.5">
        <AlertTriangle size={12} className="mt-0.5 shrink-0" />
        <span>
          <span className="font-medium">{state === "blocked" ? "Not reachable yet." : "Published pages are off."}</span> The Published
          webhooks setting in Settings → Routines is off. It controls both published forms and webhooks, so the runner serves no
          pages{state === "blocked" ? " and this link won't open" : ""}.
        </span>
      </span>
      <button type="button" ref={actionRef} className="btn h-7" onClick={onOpenSettings} data-open-published-settings>
        Open published-page settings
      </button>
    </li>
  );
}

/** Why guests can't sign up yet because no usable event is linked, or
 * null when the form is ready or doesn't use events (#321). */
export function eventReadiness(
  link: MiniApp["settings"]["event"],
  hasEventField: boolean,
  events: { id: string; open: boolean; seatsLeft: number | null }[],
  eventsLoaded: boolean,
): "no_event" | null {
  if (!eventsLoaded) return null;
  if (link.mode === "one") {
    return link.eventId?.trim() && events.some((e) => e.id === link.eventId) ? null : "no_event";
  }
  if (link.mode === "guest_picks" && hasEventField) {
    return link.eventIds.some((id) => events.some((e) => e.id === id)) ? null : "no_event";
  }
  return null;
}

/** The primary state on Share when the form has no event to sign up for
 * (#321). Points at the event picker or Events; changes nothing itself. */
export function NotReadyForGuestsView({
  eventCount,
  onChooseEvent,
  onCreateEvent,
}: {
  eventCount: number;
  onChooseEvent: () => void;
  onCreateEvent: () => void;
}) {
  return (
    <section
      className="flex max-w-[680px] flex-col gap-2 rounded-lg border border-[var(--warning,#d97706)] bg-surface px-3.5 py-3"
      role="status"
      data-share-not-ready
    >
      <p className="flex items-center gap-1.5 text-[13px] font-semibold text-text">
        <AlertTriangle size={13} className="shrink-0 text-[var(--warning,#d97706)]" />
        Not ready for guests
      </p>
      <p className="text-[12.5px] leading-relaxed text-muted">
        No event is linked, so guests who open the link can't pick an event or submit. Choose an event to take sign-ups
        {eventCount === 0 ? ". You don't have any events yet, so create one first." : "."}
      </p>
      <div className="flex flex-wrap gap-2">
        {eventCount > 0 ? (
          <button type="button" className="btn-primary" onClick={onChooseEvent} data-share-choose-event>
            Choose an event to take sign-ups
          </button>
        ) : (
          <button type="button" className="btn-primary" onClick={onCreateEvent} data-share-create-event>
            Create an event
          </button>
        )}
        {eventCount === 0 && (
          <button type="button" className="btn" onClick={onChooseEvent} data-share-choose-event>
            Open event settings
          </button>
        )}
      </div>
    </section>
  );
}

/** Shown in place of the share actions while the page is unpublished
 * (#320): the address stays visible, marked inactive, with a preview. */
export function InactiveLinkView({ link }: { link: string }) {
  return (
    <div className="flex min-w-[260px] flex-1 flex-col gap-2" data-share-inactive>
      <span className="flex items-center gap-2 text-[11.5px] font-medium text-muted">
        Link
        <span className="event-tag" data-share-inactive-tag>Inactive</span>
      </span>
      <code className="field block select-all break-all py-1.5 font-mono text-[12px] leading-relaxed text-subtle" data-share-link>
        {link}
      </code>
      <p className="text-[12px] text-muted">
        This link isn't taking answers: anyone who opens it sees that the form is closed. Turn on <strong>Published</strong> above
        to share it again. Links you already sent keep working once it's back on.
      </p>
      <div className="flex flex-wrap gap-2">
        <a className="btn" href={link} target="_blank" rel="noreferrer" data-share-preview-inactive>
          <ExternalLink size={12} /> Preview the inactive page
        </a>
      </div>
    </div>
  );
}

/** The link for `address`, or why there's none. */
export function addressLink(share: AppShare, address: ShareAddress): { link: string | null; why: string | null } {
  if (address === "local") return { link: share.localUrl, why: null };
  if (address === "network") {
    if (!share.localNetwork)
      return {
        link: null,
        why: "Local network sharing is off. Turning it on lets anyone on the same Wi-Fi open published /apps/… pages at this computer's network address over unencrypted HTTP (webhooks and the editor stay on this computer). Give this mini app an access code in Settings to keep strangers out.",
      };
    if (!share.networkUrl) return { link: null, why: "This computer isn't on a network right now, so there's no address to share." };
    return { link: share.networkUrl, why: null };
  }
  if (!share.publicUrl)
    return {
      link: null,
      why: "Type the base URL of a tunnel you set up to the runner's port (Cloudflare Tunnel, ngrok, Tailscale Funnel…) in Settings → Routines.",
    };
  return { link: share.publicUrl, why: null };
}

/** Explanation and direct setting action shown when the selected Share address isn't enabled yet (#250). */
export function ShareBlockedNoticeView({
  why,
  actionLabel,
  onAction,
  actionRef,
  actionDataAttr,
}: {
  why: string;
  actionLabel?: string;
  onAction?: () => void;
  actionRef?: React.Ref<HTMLButtonElement>;
  actionDataAttr?: string;
}) {
  return (
    <div
      className="flex max-w-[680px] flex-wrap items-center justify-between gap-3 rounded-lg border border-line bg-surface px-3.5 py-3"
      data-share-blocked
    >
      <p className="min-w-[260px] flex-1 text-[12.5px] leading-relaxed text-muted" data-share-why>
        {why}
      </p>
      {actionLabel && onAction && (
        <button
          ref={actionRef}
          type="button"
          className="btn shrink-0"
          onClick={onAction}
          data-share-action={actionDataAttr}
        >
          {actionLabel}
        </button>
      )}
    </div>
  );
}

export function MiniAppShare({ app }: { app: MiniApp }) {
  const [share, setShare] = useState<AppShare | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [address, setAddressState] = useState<ShareAddress | null>(() => savedAudience(app.id));
  const setAddress = (next: ShareAddress) => {
    setAddressState(next);
    rememberAudience(app.id, next);
  };
  const [event, setEvent] = useState("");
  const [busy, setBusy] = useState(false);
  const events = useEvents((s) => s.list);
  const eventsLoaded = useEvents((s) => s.loaded);
  const settingsOpen = useAi((s) => s.open);
  const wasSettingsOpen = useRef(false);
  const openedFromShareRef = useRef(false);
  const servingButtonRef = useRef<HTMLButtonElement>(null);
  const actionButtonRef = useRef<HTMLButtonElement>(null);
  const shareSectionRef = useRef<HTMLElement>(null);

  const load = async () => {
    try {
      const s = await api.miniAppShare(app.id);
      setShare(s);
      setError(null);
      return s;
    } catch (e) {
      setError(errorMessage(e));
      return null;
    }
  };
  useEffect(() => {
    void load().then((s) => {
      if (s) setAddressState(initialAudience(savedAudience(app.id), s));
    });
    void useEvents.getState().refresh();
    const t = setInterval(() => {
      void load();
      void useEvents.getState().refresh();
    }, 15_000);
    return () => clearInterval(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [app.id, app.slug]);

  useEffect(() => {
    const wasOpen = wasSettingsOpen.current;
    wasSettingsOpen.current = settingsOpen;
    if (!wasOpen || settingsOpen) return;
    const restoreFocus = openedFromShareRef.current;
    openedFromShareRef.current = false;
    void load().then(() => {
      if (!restoreFocus) return;
      requestAnimationFrame(() => {
        if (servingButtonRef.current?.isConnected) {
          servingButtonRef.current.focus();
        } else if (actionButtonRef.current?.isConnected) {
          actionButtonRef.current.focus();
        } else {
          shareSectionRef.current?.querySelector<HTMLElement>('[role="radio"][aria-checked="true"]')?.focus();
        }
      });
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [settingsOpen]);

  const link = app.settings.event;
  const eventKey = eventField(app.fields)?.name;
  const pickable = link.mode === "guest_picks" && eventKey
    ? events.filter((e) => link.eventIds.includes(e.id) && registrationOpen(e)
        && (link.whenFull !== "refuse" || e.seatsLeft !== 0))
    : [];

  if (error && !share) {
    return (
      <div className="mini-app-pane" role="alert">
        <p className="text-[var(--danger)]">Couldn't load where the page is: {error}</p>
        <button className="btn mt-2" onClick={() => void load()}>Retry</button>
      </div>
    );
  }
  if (!share) return <div className="mini-app-pane text-muted">Loading…</div>;

  const toggle = async () => {
    setBusy(true);
    try {
      const updated = await api.publishMiniApp(app.id, !share.published);
      useMiniApps.getState().setPublished(app.id, updated.published);
      const fresh = await load();
      const setupDone = !address || !fresh || !audienceSteps(fresh, address).setup || audienceSteps(fresh, address).setup!.done;
      toast(updated.published ? publishedToast(app.name, address, setupDone) : `${app.name} isn't taking answers now`);
    } catch (e) {
      toast(`Couldn't change it: ${errorMessage(e)}`);
    } finally {
      setBusy(false);
    }
  };

  const { link: base, why } = address ? addressLink(share, address) : { link: null, why: null };
  const steps = address ? audienceSteps(share, address) : null;
  const prefill: Record<string, string> = {};
  const picked = pickable.find((e) => e.id === event);
  if (picked && eventKey) prefill[eventKey] = picked.id;
  const selectionUnavailable = !!event && !picked;
  const full = base && !selectionUnavailable ? linkWith(base, prefill) : null;
  const testKey = JSON.stringify([
    app.revision, full, share.published, share.runnerOnline, share.publishedWebhooks,
    share.registrationNote, error,
  ]);
  const notReady = eventReadiness(link, !!eventKey, events, eventsLoaded);
  const withQr = !!full && address !== "local" && share.published;
  const seen = address === "network" ? seenAddress(app.id) : null;
  const moved = address === "network" && !!share.networkAddress && !!seen && seen !== share.networkAddress;

  const blockedAction =
    why && address === "network" && !share.localNetwork
      ? {
          label: "Open Local network setting",
          dataAttr: "local-network",
          onClick: () => {
            openedFromShareRef.current = true;
            useAi.getState().openSettings("routines", undefined, "localNetwork");
          },
        }
      : why && address === "public"
        ? {
            label: "Open Settings → Routines",
            dataAttr: "routines",
            onClick: () => {
              openedFromShareRef.current = true;
              useAi.getState().openSettings("routines");
            },
          }
        : null;

  return (
    <div className="mini-app-pane flex max-w-[760px] flex-col gap-5" data-share>
      {notReady && (
        <NotReadyForGuestsView
          eventCount={events.length}
          onChooseEvent={() => useMiniApps.getState().setTab("settings")}
          onCreateEvent={() => useApp.getState().setEvents(true)}
        />
      )}
      <section ref={shareSectionRef} className="flex flex-col gap-2">
        <h3 className="section-title !mb-0">Who should open the link?</h3>
        <ShareAddressRadioGroupView address={address} onSelect={setAddress} />
        {!address && (
          <p className="text-[12px] text-muted" data-share-choose-audience>
            Choose who it's for. The steps and the link below follow from it.
          </p>
        )}
      </section>

      <section className="flex flex-col gap-3">
        <h3 className="section-title !mb-0">
          {address
            ? steps!.left === 0
              ? `Ready for ${AUDIENCE_PHRASE[address]}`
              : `To share with ${AUDIENCE_PHRASE[address]}: ${steps!.left} ${steps!.left === 1 ? "step" : "steps"} left`
            : "Publish"}
        </h3>
        <ol className="flex flex-col gap-4" data-share-steps>
          <ShareStep n={1} done={share.published} title="Publish the page" data="publish">
            <div className="flex items-center justify-between gap-4">
              <p className="text-[12px] text-subtle">
                The background runner serves the page even with the editor closed.
                Off, the page says it isn't taking answers.
              </p>
              <Switch
                on={share.published}
                busy={busy}
                title={share.published ? "Stop taking answers on the page" : "Publish the page"}
                onClick={() => void toggle()}
              />
            </div>
            <ul className="flex flex-col gap-1 text-[12px] text-muted" data-share-status>
              <ShareReachabilityView
                state={shareReachability(share)}
                notReady={!!notReady}
                audience={address}
                setupDone={!steps?.setup || steps.setup.done}
                actionRef={servingButtonRef}
                onOpenSettings={() => {
                  openedFromShareRef.current = true;
                  useAi.getState().openSettings("routines", undefined, "publishedWebhooks");
                }}
              />
              {share.published && share.publishedWebhooks && share.registrationNote && (
                <li>{share.registrationNote}</li>
              )}
              <li data-share-routines>
                {share.routines.length === 0
                  ? "Submissions are saved. No workflow runs, so guests see your confirmation message."
                  : `Each sign-up runs ${share.routines.map((r) => `“${r}”`).join(", ")}.`}
              </li>
              {/* With no workflow, the line above already says guests see the confirmation (#385). */}
              {share.respondNote && share.routines.length > 1 && (
                <li className="text-[var(--warning-fg,inherit)]">{share.respondNote}</li>
              )}
            </ul>
          </ShareStep>
          {steps?.setup && (
            <ShareStep n={2} done={steps.setup.done} title={steps.setup.title} data="setup">
              {why ? (
                <ShareBlockedNoticeView
                  why={why}
                  actionLabel={blockedAction?.label}
                  onAction={blockedAction?.onClick}
                  actionRef={actionButtonRef}
                  actionDataAttr={blockedAction?.dataAttr}
                />
              ) : (
                <p className="text-[12px] text-muted" data-share-setup-done>
                  {address === "network"
                    ? "Local network sharing is on: devices on this network can open published pages."
                    : "Your own address is set in Settings → Routines."}
                </p>
              )}
            </ShareStep>
          )}
        </ol>
      </section>

      {/* Only with something to use: a link, or a preselected event to fix.
          While setup is pending, step 2 says what's missing (#418). */}
      {address && (full || selectionUnavailable) && (
      <section className="flex flex-col gap-3" data-share-link-section>
        <h3 className="section-title !mb-0">Link</h3>
        {(pickable.length > 0 || selectionUnavailable) && (
          <label className="flex items-center gap-2 self-start whitespace-nowrap text-[12px] text-muted">
            Preselect event
            <select className="field !w-72" value={event} onChange={(e) => setEvent(e.target.value)} aria-label="Preselect event">
              <option value="">None: the guest picks</option>
              {selectionUnavailable && <option value={event} disabled>Selected event is unavailable</option>}
              {pickable.map((e) => (
                <option key={e.id} value={e.id}>
                  {e.name} · {eventWhen(e).split(" – ")[0]}
                </option>
              ))}
            </select>
          </label>
        )}

        {selectionUnavailable && (
          <p role="status" className="text-[12.5px] text-[var(--danger)]">
            The selected event is no longer available. Choose another event or select “None: the guest picks” to share the general link.
          </p>
        )}

        {full && !share.published && <InactiveLinkView link={full} />}

        {full && share.published && (
          <div className="flex flex-wrap items-start gap-5">
            {withQr && (
              <QrCard link={full} name={app.name} onShown={() => {
                  if (share.networkAddress && address === "network") rememberAddress(app.id, share.networkAddress);
                }} />
            )}
            <div className="flex min-w-[260px] flex-1 flex-col gap-2">
              <span className="text-[11.5px] font-medium text-muted">Link</span>
              <code className="field block select-all break-all py-1.5 font-mono text-[12px] leading-relaxed" data-share-link>
                {full}
              </code>
              <div className="flex flex-wrap gap-2">
                <CopyLink link={full} />
                {withQr && <DownloadPng link={full} name={app.name} />}
                <a className="btn" href={full} target="_blank" rel="noreferrer">
                  <ExternalLink size={12} /> Open
                </a>
                {address === "public" && !error && <TestShareLink key={testKey} appId={app.id} eventId={picked?.id} />}
              </div>
              {!withQr && (
                /* A local-only address has no QR card: the note sits by the link instead (#386). */
                <p className="flex items-start gap-1.5 text-[12px] text-muted" data-share-no-qr>
                  <AlertTriangle size={12} className="mt-0.5 shrink-0" />
                  This link works only on this computer. To open it on a phone, choose People on my Wi-Fi or People elsewhere above.
                </p>
              )}
              {moved && (
                <p className="flex items-start gap-1.5 text-[12px] text-[var(--danger)]" data-share-moved>
                  <AlertTriangle size={12} className="mt-0.5 shrink-0" />
                  This computer's network address changed (it was {seen}). Codes printed before don't work any more; print this one.
                </p>
              )}
              {address === "network" && (
                <p className="text-[11.5px] text-subtle">
                  Anyone on this network can open it, and the traffic isn't encrypted. An access code (Settings tab) keeps strangers
                  out.
                </p>
              )}
              {app.settings.accessCode.trim() && (
                <p className="text-[11.5px] text-subtle">The link and code never include the access code: give it to guests separately.</p>
              )}
            </div>
          </div>
        )}
      </section>
      )}
    </div>
  );
}

function TestShareLink({ appId, eventId }: { appId: string; eventId?: string }) {
  const [result, setResult] = useState<LinkTest | null>(null);
  const [testing, setTesting] = useState(false);
  return (
    <>
      <button
        className="btn"
        disabled={testing}
        onClick={async () => {
          setResult(null);
          setTesting(true);
          try {
            setResult(await api.testMiniAppLink(appId, eventId));
          } catch (e) {
            setResult({ ok: false, status: null, message: errorMessage(e) });
          } finally {
            setTesting(false);
          }
        }}
      >
        {testing ? "Testing…" : "Test link"}
      </button>
      {result && (
        <p className={clsx("basis-full text-[12px]", result.ok ? "text-muted" : "text-[var(--danger)]")} role="status" data-share-test>
          {result.ok && <Check size={12} className="mr-1 inline" />}
          {result.message}
        </p>
      )}
    </>
  );
}

/** The code, with the app's name and the link under it. */
/** The on-screen code and the form's name. The full link is shown once, in
 * the Link field beside Copy link and Open; the downloaded PNG keeps it (#336). */
function QrCard({ link, name, onShown }: { link: string; name: string; onShown: () => void }) {
  const m = useMemo(() => qrMatrix(link), [link]);
  const d = useMemo(() => qrPath(m), [m]);
  useEffect(() => {
    onShown();
  }, [link]); // eslint-disable-line react-hooks/exhaustive-deps
  return (
    <figure className="qr-card" data-qr data-qr-link={link}>
      <svg viewBox={`0 0 ${m.size} ${m.size}`} width={208} height={208} role="img" aria-label={`QR code for ${link}`} shapeRendering="crispEdges">
        <rect width={m.size} height={m.size} fill="#fff" />
        <path d={d} fill="#000" />
      </svg>
      <figcaption>
        <strong>{name}</strong>
      </figcaption>
    </figure>
  );
}

function CopyLink({ link }: { link: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <button
      className="btn"
      onClick={async () => {
        try {
          await navigator.clipboard.writeText(link);
          setCopied(true);
          setTimeout(() => setCopied(false), 1500);
        } catch {
          toast("Couldn't copy: select the link and copy it");
        }
      }}
    >
      {copied ? <Check size={12} /> : <Copy size={12} />} {copied ? "Copied" : "Copy link"}
    </button>
  );
}

function DownloadPng({ link, name }: { link: string; name: string }) {
  return (
    <button
      className="btn"
      onClick={async () => {
        try {
          const blob = await qrPng(link, name);
          const where = await api.exportMiniAppQr(name, new Uint8Array(await blob.arrayBuffer()));
          if (where) toast(`Saved ${where}`);
        } catch (e) {
          toast(`Couldn't save the PNG: ${errorMessage(e)}`);
        }
      }}
    >
      <Download size={12} /> Download PNG
    </button>
  );
}
