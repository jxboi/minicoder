// People across forms (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 1): their
// customer IDs, contact details and records, and **Forget this person**.
import { useCallback, useEffect, useState } from "react";
import { Search, Trash2, Users } from "lucide-react";
import { api } from "../lib/ipc";
import type { ForgetCounts, Person, PersonDetail } from "../lib/types";
import { toast } from "../store/toast";
import { ModalDialog } from "./ModalDialog";

const when = (ms: number) =>
  new Date(ms).toLocaleString(undefined, { day: "numeric", month: "short", year: "numeric", hour: "2-digit", minute: "2-digit" });

const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

/** "3 records, 2 lists, 14 runs and 1 saved test". */
export function wipeSummary(c: ForgetCounts): string {
  const parts = [
    plural(c.records, "record"),
    c.lists ? plural(c.lists, "list") : null,
    c.runs ? plural(c.runs, "run") : null,
    c.tests ? plural(c.tests, "saved test") : null,
    c.emails ? plural(c.emails, "email") : null,
  ].filter((p): p is string => !!p);
  return parts.length > 1 ? `${parts.slice(0, -1).join(", ")} and ${parts.at(-1)}` : parts[0];
}

export function People() {
  const [search, setSearch] = useState("");
  const [people, setPeople] = useState<Person[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [detail, setDetail] = useState<PersonDetail | null>(null);
  const [forgetting, setForgetting] = useState(false);

  const refresh = useCallback(async () => {
    try {
      setPeople(await api.listPeople(search));
      setError(null);
    } catch (e) {
      setError(String(e));
    }
  }, [search]);

  useEffect(() => {
    const t = setTimeout(() => void refresh(), 150);
    return () => clearTimeout(t);
  }, [refresh]);

  useEffect(() => {
    if (!selected) return setDetail(null);
    let live = true;
    api.getPerson(selected).then((d) => live && setDetail(d), () => live && setDetail(null));
    return () => {
      live = false;
    };
  }, [selected, people]);

  return (
    <div className="inbox mini-apps flex min-h-0 min-w-0 flex-1 flex-col">
      <header data-tauri-drag-region className="inbox-head">
        <Users size={15} className="text-subtle" />
        <h1>People</h1>
        <span className="text-muted">Everyone who signed up, across forms</span>
      </header>
      <div className="flex min-h-0 flex-1">
        <nav className="mini-app-list people-list" aria-label="People">
          <label className="people-search">
            <Search size={13} className="shrink-0 text-subtle" />
            <input
              aria-label="Search people"
              placeholder="Name, email, phone or ID"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
            />
          </label>
          {error && (
            <div className="mb-2 flex flex-col gap-2 rounded border border-line px-2 py-2" role="alert">
              <p>Couldn't load people.</p>
              <button className="btn self-start" onClick={() => void refresh()}>Retry</button>
            </div>
          )}
          {people?.map((p) => (
            <button key={p.id} className="event-item" data-active={p.id === selected || undefined} onClick={() => setSelected(p.id)}>
              <span className="flex min-w-0 items-center gap-1.5">
                <span className="min-w-0 truncate font-medium text-text">{p.name || p.email || p.phone || "No name"}</span>
                <span className="event-tag ml-auto shrink-0 tabular-nums">{p.customerId}</span>
              </span>
              <span className="truncate text-[11.5px] text-subtle">{p.email ?? p.phone ?? ""}</span>
            </button>
          ))}
        </nav>
        {!detail ? (
          <div className="inbox-empty flex-1 overflow-y-auto">
            <Users size={22} className="text-subtle" />
            {people === null ? (
              <p className="text-muted">Loading…</p>
            ) : people.length === 0 && !search ? (
              <>
                <p className="font-medium">No people yet.</p>
                <p className="max-w-[440px] text-muted">
                  Each sign-up on a form is matched to a person by email (or as the form's Settings say), and each person gets
                  a customer ID that stays the same on every form.
                </p>
              </>
            ) : (
              <p className="text-muted">{people.length ? "Pick a person." : "Nobody matches."}</p>
            )}
          </div>
        ) : (
          <PersonPage detail={detail} onForget={() => setForgetting(true)} />
        )}
      </div>
      {forgetting && detail && (
        <ForgetDialog
          person={detail.person}
          onClose={() => setForgetting(false)}
          onDone={(counts) => {
            setForgetting(false);
            setSelected(null);
            toast(`Forgot ${detail.person.customerId}: ${wipeSummary(counts)} wiped.`);
            void refresh();
          }}
        />
      )}
    </div>
  );
}

function PersonPage({ detail, onForget }: { detail: PersonDetail; onForget: () => void }) {
  const { person, records } = detail;
  return (
    <section className="min-w-0 flex-1 overflow-y-auto" aria-label={person.name || person.customerId} data-person-page>
      <div className="mini-app-head flex-wrap">
        <div className="flex min-w-0 flex-col">
          <h2 className="text-[17px] font-semibold">{person.name || "No name"}</h2>
          <span className="text-[12px] text-muted">First seen {when(person.createdAt)}</span>
        </div>
        <div className="ml-auto flex items-center gap-2">
          <button className="btn shrink-0 whitespace-nowrap" onClick={onForget} title="Wipe this person everywhere">
            <Trash2 size={13} /> Forget this person
          </button>
        </div>
      </div>
      <div className="flex flex-col gap-5 px-6 pb-8">
        <dl className="person-facts">
          <div>
            <dt>Customer ID</dt>
            <dd className="tabular-nums" data-customer-id>{person.customerId}</dd>
          </div>
          <div>
            <dt>Email</dt>
            <dd>{person.email ?? "—"}</dd>
          </div>
          <div>
            <dt>Phone</dt>
            <dd>{person.phone ?? "—"}</dd>
          </div>
        </dl>
        <div className="flex flex-col gap-2">
          <h3 className="text-[13px] font-semibold">Records · {records.length}</h3>
          {records.length === 0 ? (
            <p className="text-[12.5px] text-muted">No records.</p>
          ) : (
            <div className="data-table-wrap">
              <table className="data-table" aria-label="Records">
                <thead>
                  <tr>
                    <th>Form</th>
                    <th>Confirmation</th>
                    <th>Status</th>
                    <th>Received</th>
                  </tr>
                </thead>
                <tbody>
                  {records.map(({ record, appName }) => (
                    <tr key={record.id}>
                      <td>{appName}</td>
                      <td className="tabular-nums">{record.confirmation}</td>
                      <td>{record.status === "confirmed" ? "Confirmed" : record.status === "full" ? "Full" : record.status === "waitlisted" ? "Waitlisted" : "—"}</td>
                      <td>{when(record.createdAt)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </div>
      </div>
    </section>
  );
}

function ForgetDialog({ person, onClose, onDone }: { person: Person; onClose: () => void; onDone: (c: ForgetCounts) => void }) {
  const [counts, setCounts] = useState<ForgetCounts | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    api.forgetPreview(person.id).then(setCounts, (e) => setFailed(String(e)));
  }, [person.id]);
  const confirm = async () => {
    setBusy(true);
    try {
      onDone(await api.forgetPerson(person.id));
    } catch (e) {
      setFailed(String(e));
      setBusy(false);
    }
  };
  const who = person.name || person.customerId;
  return (
    <ModalDialog label={`Forget ${who}`} width={460} className="gap-3 p-5" onClose={busy ? () => {} : onClose}>
      <h2 className="text-[14px] font-semibold">Forget {who}?</h2>
      <p className="text-[12.5px] text-muted" data-forget-summary>
        {failed ?? (counts === null ? "Checking what to wipe…" : `This wipes ${wipeSummary(counts)}.`)}
      </p>
      <ul className="flex list-disc flex-col gap-1 pl-5 text-[12.5px] text-muted">
        <li>Their answers go from every record; seat counts and Overview totals stay the same.</li>
        <li>Runs that used their records lose their inputs and outputs; other runs, chats and Inbox items lose every mention of them.</li>
        <li>Saved tests that mention them are deleted. Mail queued to them is dropped.</li>
        <li>
          Their customer ID <span className="tabular-nums">{person.customerId}</span> is never given to anyone else.
        </li>
        <li>Emails already delivered stay in their mailbox and yours: MiniCoder can't reach those.</li>
      </ul>
      <p className="text-[12.5px] font-medium text-text">This can't be undone.</p>
      <div className="flex justify-end gap-2">
        <button type="button" className="btn" onClick={onClose} disabled={busy} autoFocus data-modal-initial>
          Cancel
        </button>
        <button type="button" className="btn-danger" disabled={busy || counts === null} onClick={() => void confirm()}>
          {busy ? "Forgetting…" : "Forget this person"}
        </button>
      </div>
    </ModalDialog>
  );
}
