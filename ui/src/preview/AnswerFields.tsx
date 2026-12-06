// A Wait for answers node's fields, to fill in from Preview's Waits card
// or the Inbox. Checked by the same rules as the answer link
// (`form-fields.ts`); errors show once Send has been pressed.
import { useMemo, useState } from "react";
import { Link2, Send } from "lucide-react";
import { fieldError, formFields, initialValue, typedValue, type FieldValue } from "../lib/form-fields";
import type { JsonValue, OpenWait } from "../lib/types";
import { toast } from "../store/toast";
import { useWaits, waitId } from "../store/waits";
import { FieldInput } from "./InputForm";

export function AnswerFields({ w, idPrefix }: { w: OpenWait; idPrefix: string }) {
  const fields = useMemo(() => formFields(w.wait.fields ?? []).filter((f) => f.type !== "hidden"), [w.wait.fields]);
  const [typed, setTyped] = useState<Record<string, FieldValue>>({});
  const [tried, setTried] = useState(false);
  const busy = useWaits((s) => !!s.busy[waitId(w)]);
  const value = (name: string) => {
    const f = fields.find((x) => x.name === name)!;
    return initialValue(f, Object.hasOwn(typed, name) ? typed[name] : f.type === "checkbox" ? false : "");
  };
  const errors = fields.map((f) => fieldError(f, value(f.name)));
  const send = async () => {
    setTried(true);
    if (errors.some(Boolean)) return;
    const data: Record<string, JsonValue> = {};
    for (const f of fields) data[f.name] = typedValue(f, value(f.name));
    await useWaits.getState().submit(w, data);
  };
  return (
    <form
      className="flex flex-col gap-3"
      data-answer-fields
      onSubmit={(e) => {
        e.preventDefault();
        void send();
      }}
    >
      {fields.map((f, i) => (
        <FieldInput
          key={f.name}
          idPrefix={`${idPrefix}-${waitId(w).replace(/\W+/g, "-")}`}
          field={f}
          value={value(f.name)}
          error={tried ? errors[i] : null}
          onChange={(v) => setTyped((t) => ({ ...t, [f.name]: v }))}
        />
      ))}
      <div className="flex flex-wrap items-center gap-1.5">
        <button type="submit" className="btn-primary h-7" disabled={busy}>
          <Send size={11} /> {busy ? "Sending…" : "Send answers"}
        </button>
        <span className="flex-1" />
        {w.link && (
          <button
            type="button"
            className="btn h-7 text-[11.5px]"
            title={w.link}
            onClick={() =>
              void navigator.clipboard?.writeText(w.link!).then(
                () => toast("Copied the answer link"),
                () => toast("Couldn't copy the answer link"),
              )
            }
          >
            <Link2 size={11} /> Copy answer link
          </button>
        )}
      </div>
    </form>
  );
}
