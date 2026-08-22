"use client";

import { useCallback, useEffect, useState } from "react";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { companyOsUrl } from "@/app/lib/company-api-url";
import { isNumberValue, isRecordValue, isStringValue } from "@/app/lib/json-value";
import type { JsonObject, JsonValue } from "@/app/lib/json-value";

type Channel = {
  id: string;
  kind: string;
  name?: string | null;
  bead_id?: string | null;
};

type Message = {
  id: string;
  sequence: number;
  sender: string;
  body: string;
  created_at?: string;
};

type Presence = {
  principal: string;
  last_heartbeat?: string;
  expires_at?: string;
};

type ModerationEntry = {
  message_id: string;
  message_sequence: number;
  sender: string;
  message_created_at: string;
  action: "hide" | "expire";
  reason: string;
  actor: string;
  event_sequence: number;
  event_created_at: string;
};

type ModerationAction = "hide" | "restore" | "expire";

function parseChannel(value: JsonValue): Channel | null {
  if (!isRecordValue(value) || !isStringValue(value.id) || !isStringValue(value.kind)) return null;
  return {
    id: value.id,
    kind: value.kind,
    name: value.name === null || isStringValue(value.name) ? value.name : null,
    bead_id: value.bead_id === null || isStringValue(value.bead_id) ? value.bead_id : null,
  };
}

function parseMessage(value: JsonValue): Message | null {
  if (!isRecordValue(value) || !isStringValue(value.id) || !isNumberValue(value.sequence) || !isStringValue(value.sender) || !isStringValue(value.body)) return null;
  return {
    id: value.id,
    sequence: value.sequence,
    sender: value.sender,
    body: value.body,
    created_at: isStringValue(value.created_at) ? value.created_at : undefined,
  };
}

function parsePresence(value: JsonValue): Presence | null {
  if (!isRecordValue(value) || !isStringValue(value.principal)) return null;
  return {
    principal: value.principal,
    last_heartbeat: isStringValue(value.last_heartbeat) ? value.last_heartbeat : undefined,
    expires_at: isStringValue(value.expires_at) ? value.expires_at : undefined,
  };
}

function isModerationEventAction(value: JsonValue | undefined): value is "hide" | "expire" {
  return value === "hide" || value === "expire";
}

function parseModerationEntry(value: JsonValue): ModerationEntry | null {
  if (
    !isRecordValue(value) ||
    !isStringValue(value.message_id) ||
    !isNumberValue(value.message_sequence) ||
    !isStringValue(value.sender) ||
    !isStringValue(value.message_created_at) ||
    !isModerationEventAction(value.action) ||
    !isStringValue(value.reason) ||
    !isStringValue(value.actor) ||
    !isNumberValue(value.event_sequence) ||
    !isStringValue(value.event_created_at)
  ) {
    return null;
  }
  return {
    message_id: value.message_id,
    message_sequence: value.message_sequence,
    sender: value.sender,
    message_created_at: value.message_created_at,
    action: value.action,
    reason: value.reason,
    actor: value.actor,
    event_sequence: value.event_sequence,
    event_created_at: value.event_created_at,
  };
}

function channelLabel(channel: Channel) {
  return channel.bead_id ?? channel.name ?? channel.kind;
}

function stamp(value?: string) {
  if (!value) return "time unavailable";
  const date = new Date(value);
  return Number.isNaN(date.valueOf()) ? value : date.toLocaleString();
}

function presenceFreshness(entry: Presence, now: number) {
  const heartbeat = entry.last_heartbeat ? Date.parse(entry.last_heartbeat) : Number.NaN;
  const expiry = entry.expires_at ? Date.parse(entry.expires_at) : Number.NaN;
  if (!Number.isFinite(heartbeat) || !Number.isFinite(expiry)) return "freshness unavailable";
  const ageSeconds = Math.max(0, Math.floor((now - heartbeat) / 1000));
  if (expiry <= now) return `stale · ${ageSeconds}s since heartbeat`;
  const remainingSeconds = Math.ceil((expiry - now) / 1000);
  return `${ageSeconds}s since heartbeat · expires in ${remainingSeconds}s`;
}

async function jsonOrError(response: Response): Promise<JsonObject> {
  const raw: JsonValue = await response.json().catch(() => null);
  const payload = isRecordValue(raw) ? raw : {};
  if (!response.ok) {
    throw new Error(isStringValue(payload.error) ? payload.error : "Company OS request failed");
  }
  return payload;
}

export default function CoordinationPage() {
  const { apiBase, companyId } = useWorkspace();
  const [channels, setChannels] = useState<Channel[]>([]);
  const [active, setActive] = useState<Channel | null>(null);
  const [messages, setMessages] = useState<Message[]>([]);
  const [presence, setPresence] = useState<Presence[]>([]);
  const [rosterNow, setRosterNow] = useState(() => Date.now());
  const [moderationLedger, setModerationLedger] = useState<ModerationEntry[]>([]);
  const [body, setBody] = useState("");
  const [moderationReason, setModerationReason] = useState("");
  const [moderatingMessageId, setModeratingMessageId] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const base = companyId ? `/api/company/companies/${companyId}/agent-channels` : null;

  const request = useCallback((path: string, init?: RequestInit) => {
    return fetch(companyOsUrl(apiBase, path), init).then(jsonOrError);
  }, [apiBase]);

  const refreshPresence = useCallback(async (channel: Channel) => {
    if (!base) return;
    const payload = await request(`${base}/${channel.id}/presence`);
    if (Array.isArray(payload.presence)) {
      setPresence(payload.presence.map(parsePresence).filter((item): item is Presence => item !== null));
      return;
    }
    setPresence(Array.isArray(payload.present)
      ? payload.present.filter(isStringValue).map((principal) => ({ principal }))
      : []);
  }, [base, request]);

  const refreshModerationLedger = useCallback(async (channel: Channel, silent = false) => {
    if (!base) return;
    try {
      const payload = await request(`${base}/${channel.id}/moderation?limit=100`);
      setModerationLedger(Array.isArray(payload.entries) ? payload.entries.map(parseModerationEntry).filter((entry): entry is ModerationEntry => entry !== null) : []);
    } catch (cause) {
      // The ledger is intentionally admin-token-gated. A normal participant
      // can still read/send/ack without seeing hidden-message metadata.
      setModerationLedger([]);
      if (!silent) throw cause;
    }
  }, [base, request]);

  const load = useCallback(async (channel: Channel) => {
    if (!base) return;
    setBusy("load");
    setError(null);
    try {
      const payload = await request(`${base}/${channel.id}/messages?limit=100`);
      const nextMessages = Array.isArray(payload.messages) ? payload.messages.map(parseMessage).filter((message): message is Message => message !== null) : [];
      setMessages(nextMessages);
      const lastSequence = nextMessages.at(-1)?.sequence;
      if (lastSequence !== undefined) {
        await request(`${base}/${channel.id}/cursor`, {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ through_seq: lastSequence }),
        });
      }
      await Promise.all([refreshPresence(channel), refreshModerationLedger(channel, true)]);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(null);
    }
  }, [base, refreshModerationLedger, refreshPresence, request]);

  const refreshChannels = useCallback(async () => {
    if (!base) {
      setChannels([]);
      setActive(null);
      return;
    }
    try {
      const payload = await request(base);
      setChannels(Array.isArray(payload.channels) ? payload.channels.map(parseChannel).filter((channel): channel is Channel => channel !== null) : []);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  }, [base, request]);

  useEffect(() => { void refreshChannels(); }, [refreshChannels]);
  useEffect(() => {
    const timer = window.setInterval(() => setRosterNow(Date.now()), 15_000);
    return () => window.clearInterval(timer);
  }, []);
  useEffect(() => {
    if (active) void load(active);
  }, [active?.id]); // A new selected channel is an explicit durable read boundary.

  const selectChannel = (channel: Channel) => {
    setActive(channel);
    setMessages([]);
    setPresence([]);
    setModerationLedger([]);
    setNotice(null);
    setError(null);
  };

  const send = async () => {
    if (!active || !base || !body.trim()) return;
    setBusy("send");
    setError(null);
    try {
      await request(`${base}/${active.id}/messages`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          idempotency_key: crypto.randomUUID(),
          body: body.trim(),
          attachment_refs: [],
        }),
      });
      setBody("");
      setNotice("Durable message recorded with its governance receipt.");
      await load(active);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(null);
    }
  };

  const acknowledge = async (message: Message) => {
    if (!base) return;
    setBusy(`ack-${message.id}`);
    setError(null);
    try {
      await request(`/api/company/companies/${companyId}/agent-channel-messages/${message.id}/ack`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({}),
      });
      setNotice(`Acknowledgement recorded for sequence ${message.sequence}.`);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(null);
    }
  };

  const announcePresence = async () => {
    if (!active || !base) return;
    setBusy("presence");
    setError(null);
    try {
      await request(`${base}/${active.id}/presence`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ ttl_secs: 60 }),
      });
      await refreshPresence(active);
      setNotice("Presence refreshed for 60 seconds. It is advisory, not scheduling authority.");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(null);
    }
  };

  const moderate = async (messageId: string, action: ModerationAction) => {
    if (!active || !base || !moderationReason.trim()) return;
    setBusy(`moderation-${messageId}`);
    setError(null);
    try {
      await request(`/api/company/companies/${companyId}/agent-channel-messages/${messageId}/moderation`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ action, reason: moderationReason.trim() }),
      });
      setModeratingMessageId(null);
      setModerationReason("");
      setNotice(`${action} fact recorded. The original message was not modified.`);
      await load(active);
      await refreshModerationLedger(active, false);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(null);
    }
  };

  if (!companyId) {
    return <main className="mx-auto max-w-5xl px-6 py-16 text-sm text-muted-foreground">Select a company to inspect durable coordination.</main>;
  }

  return (
    <main data-testid="coordination-surface" className="mx-auto max-w-6xl px-6 py-8 text-foreground">
      <header className="max-w-3xl border-b border-border pb-7">
        <p className="pc-page-eyebrow">Team</p>
        <h1 className="pc-page-title">Agent coordination</h1>
        <p className="pc-page-desc">A receipt-backed handoff surface. Beads remains task authority; dialogue remains conversation authority; this channel is only their durable coordination projection.</p>
      </header>

      {error ? <p role="alert" className="mt-5 border-l-2 border-red-400 bg-red-400/5 px-3 py-2 text-sm text-red-200">{error}</p> : null}
      {notice ? <p aria-live="polite" className="mt-5 border-l-2 border-emerald-400 bg-emerald-400/5 px-3 py-2 text-sm text-emerald-100">{notice}</p> : null}

      <div className="mt-8 grid gap-8 lg:grid-cols-[14rem_minmax(0,1fr)]">
        <aside aria-label="Coordination channels" className="border-r border-white/10 pr-4">
          <div className="flex items-center justify-between gap-2">
            <h2 className="font-mono text-[10px] uppercase tracking-[0.18em] text-[#89898f]">Channels</h2>
            <button type="button" onClick={() => void refreshChannels()} className="text-xs text-[#79b8ff] hover:text-white">Refresh</button>
          </div>
          <div className="mt-3 space-y-1">
            {channels.map((channel) => {
              const selected = active?.id === channel.id;
              return <button key={channel.id} type="button" onClick={() => selectChannel(channel)} aria-pressed={selected} className={`block w-full border-l-2 px-3 py-2.5 text-left text-sm transition-colors ${selected ? "border-primary bg-muted text-foreground" : "border-transparent text-muted-foreground hover:bg-muted/70 hover:text-foreground"}`}><span className="block truncate font-medium">{channelLabel(channel)}</span><span className="mt-1 block font-mono text-[10px] uppercase tracking-[0.12em] text-muted-foreground">{channel.kind.replace("_", " ")}</span></button>;
            })}
            {channels.length === 0 ? <p className="px-3 py-5 text-xs leading-5 text-[#89898f]">No durable channels yet. Create a named, direct, task-thread, or broadcast channel through the Company OS API.</p> : null}
          </div>
        </aside>

        <section aria-live="polite" className="min-w-0">
          {!active ? <div className="border border-dashed border-white/15 px-5 py-12 text-sm text-[#aaaab0]">Choose a durable channel to read its receipt-backed message stream.</div> : <>
            <div className="flex flex-wrap items-start justify-between gap-4 border-b border-white/10 pb-4">
              <div><p className="font-mono text-[10px] uppercase tracking-[0.18em] text-[#89898f]">Active channel</p><h2 className="mt-1 text-xl font-semibold">{channelLabel(active)}</h2></div>
              <div className="flex flex-wrap gap-2"><button type="button" onClick={() => void announcePresence()} disabled={busy === "presence"} className="border border-white/15 px-3 py-2 text-xs font-medium hover:border-white/35 disabled:opacity-50">{busy === "presence" ? "Refreshing…" : "I am present"}</button><button type="button" onClick={() => void load(active)} disabled={busy === "load"} className="border border-white/15 px-3 py-2 text-xs font-medium hover:border-white/35 disabled:opacity-50">{busy === "load" ? "Reading…" : "Refresh stream"}</button></div>
            </div>

            <section aria-labelledby="presence-heading" className="border-b border-white/10 py-4"><h3 id="presence-heading" className="font-mono text-[10px] uppercase tracking-[0.18em] text-[#89898f]">Live roster · advisory presence</h3><div className="mt-2 flex flex-wrap gap-2">{presence.map((entry) => <span key={entry.principal} className="border border-white/10 px-2 py-1 text-xs text-[#aaaab0]"><strong className="font-medium text-[#e8e8e8]">{entry.principal}</strong><span className="ml-2 text-[#77777f]">{presenceFreshness(entry, rosterNow)}</span></span>)}{presence.length === 0 ? <p className="text-xs text-[#77777f]">No unexpired heartbeat</p> : null}</div><p className="mt-2 text-xs text-[#77777f]">Presence never grants work, mutation, or scheduling authority.</p></section>

            <div data-testid="coordination-message-stream" className="divide-y divide-white/10">
              {messages.map((message) => <article key={message.id} className="py-5"><div className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1"><div><span className="font-medium">{message.sender}</span><span className="ml-2 font-mono text-[10px] text-[#77777f]">SEQ {message.sequence}</span></div><time className="text-xs text-[#77777f]">{stamp(message.created_at)}</time></div><p className="mt-2 whitespace-pre-wrap text-sm leading-6 text-[#e8e8e8]">{message.body}</p><div className="mt-3 flex flex-wrap gap-2"><button type="button" onClick={() => void acknowledge(message)} disabled={busy === `ack-${message.id}`} className="text-xs text-[#79b8ff] hover:text-white disabled:opacity-50">{busy === `ack-${message.id}` ? "Acknowledging…" : "Acknowledge"}</button><button type="button" onClick={() => { setModeratingMessageId(moderatingMessageId === message.id ? null : message.id); setModerationReason(""); }} className="text-xs text-[#aaaab0] hover:text-white">Moderate visibility</button></div>{moderatingMessageId === message.id ? <form onSubmit={(event) => { event.preventDefault(); void moderate(message.id, "hide"); }} className="mt-3 border-l border-amber-300/50 pl-3"><label htmlFor={`moderation-reason-${message.id}`} className="block text-xs font-medium text-amber-100">Visibility fact (owner/admin principal session required)</label><textarea id={`moderation-reason-${message.id}`} value={moderationReason} onChange={(event) => setModerationReason(event.target.value)} maxLength={512} required className="mt-2 min-h-20 w-full border border-white/15 bg-black/20 p-2 text-sm" placeholder="Why this visibility action is needed"/><div className="mt-2 flex flex-wrap gap-2"><button type="submit" disabled={!moderationReason.trim() || busy === `moderation-${message.id}`} className="border border-amber-300/40 px-3 py-1.5 text-xs text-amber-100 disabled:opacity-50">Hide from ordinary delivery</button><button type="button" onClick={() => void moderate(message.id, "expire")} disabled={!moderationReason.trim() || busy === `moderation-${message.id}`} className="border border-white/15 px-3 py-1.5 text-xs disabled:opacity-50">Expire by retention</button></div></form> : null}</article>)}
              {messages.length === 0 && busy !== "load" ? <p className="py-10 text-sm text-[#89898f]">No visible messages after this cursor. Hidden and expired records, if any, appear only in the operator visibility ledger below.</p> : null}
            </div>

            <form className="mt-4 border-t border-white/10 pt-5" onSubmit={(event) => { event.preventDefault(); void send(); }}><label htmlFor="durable-message" className="font-mono text-[10px] uppercase tracking-[0.18em] text-[#89898f]">New durable message</label><textarea id="durable-message" value={body} onChange={(event) => setBody(event.target.value)} maxLength={16384} className="mt-2 min-h-28 w-full border border-white/15 bg-black/20 p-3 text-sm leading-6" placeholder="Keep long discussion in dialogue or artifacts; this channel holds bounded handoff text."/><div className="mt-2 flex items-center justify-between gap-3"><span className="text-xs text-[#77777f]">{body.length.toLocaleString()} / 16,384 characters · attachment references only</span><button type="submit" disabled={!body.trim() || busy === "send"} className="bg-[#5b9bf6] px-4 py-2 text-sm font-medium text-[#101114] hover:bg-[#79b8ff] disabled:opacity-50">{busy === "send" ? "Recording…" : "Send durable message"}</button></div></form>

            <section data-testid="coordination-moderation-ledger" aria-labelledby="moderation-ledger-heading" className="mt-8 border-t border-white/10 pt-5"><div className="flex flex-wrap items-center justify-between gap-3"><div><p className="font-mono text-[10px] uppercase tracking-[0.18em] text-[#89898f]">Operator-only</p><h3 id="moderation-ledger-heading" className="mt-1 text-sm font-semibold">Visibility ledger</h3></div><button type="button" onClick={() => active && void refreshModerationLedger(active)} className="text-xs text-[#79b8ff] hover:text-white">Refresh ledger</button></div><p className="mt-2 text-xs leading-5 text-[#77777f]">Entries contain immutable visibility evidence, never original message text. Restore appends a new fact and re-exposes the original immutable message.</p><div className="mt-4 divide-y divide-white/10 border-y border-white/10">{moderationLedger.map((entry) => <div key={entry.message_id} className="flex flex-wrap items-center justify-between gap-4 py-3"><div className="min-w-0"><p className="text-sm"><span className="font-mono text-xs text-[#aaaab0]">SEQ {entry.message_sequence}</span><span className="ml-2">{entry.action} by {entry.actor}</span></p><p className="mt-1 truncate text-xs text-[#77777f]">{entry.reason} · {stamp(entry.event_created_at)}</p></div><button type="button" onClick={() => { setModeratingMessageId(entry.message_id); setModerationReason(""); }} className="text-xs text-[#79b8ff] hover:text-white">Restore with reason</button>{moderatingMessageId === entry.message_id ? <form onSubmit={(event) => { event.preventDefault(); void moderate(entry.message_id, "restore"); }} className="basis-full border-l border-emerald-300/50 pl-3"><label htmlFor={`restore-reason-${entry.message_id}`} className="text-xs text-emerald-100">Restore reason</label><textarea id={`restore-reason-${entry.message_id}`} value={moderationReason} onChange={(event) => setModerationReason(event.target.value)} maxLength={512} required className="mt-2 min-h-16 w-full border border-white/15 bg-black/20 p-2 text-sm"/><button type="submit" disabled={!moderationReason.trim() || busy === `moderation-${entry.message_id}`} className="mt-2 border border-emerald-300/40 px-3 py-1.5 text-xs text-emerald-100 disabled:opacity-50">Restore ordinary delivery</button></form> : null}</div>)}{moderationLedger.length === 0 ? <p className="py-4 text-xs text-[#77777f]">No hidden or expired entries, or no authenticated owner/admin principal session is active.</p> : null}</div></section>
          </>}
        </section>
      </div>
    </main>
  );
}
