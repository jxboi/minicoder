import { useId, useState } from "react";
import type { JsonValue } from "../lib/types";
import { Field, type FieldSchema } from "./SchemaForm";

const DAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

function simpleSchedule(cron: string) {
  const match = /^(\d{1,2})\s+(\d{1,2})\s+\*\s+\*\s+(\*|[0-6](?:-[0-6])?(?:,[0-6](?:-[0-6])?)*)$/.exec(cron.trim());
  if (!match) return null;
  const [, minute, hour, weekdays] = match;
  if (Number(minute) > 59 || Number(hour) > 23) return null;
  const days = new Set<number>();
  if (weekdays !== "*") {
    for (const part of weekdays.split(",")) {
      const [first, last = first] = part.split("-").map(Number);
      if (first > last) return null;
      for (let day = first; day <= last; day++) days.add(day);
    }
  }
  return { time: `${hour.padStart(2, "0")}:${minute.padStart(2, "0")}`, days: [...days].sort() };
}

export function ScheduleEditor({ config, schema, onChange }: {
  config: Record<string, JsonValue>;
  schema: FieldSchema;
  onChange: (key: string, value: JsonValue) => void;
}) {
  const id = useId();
  const cronField = schema.properties?.cron;
  const zoneField = schema.properties?.timezone;
  const cron = String(config.cron ?? cronField?.default ?? "");
  const simple = simpleSchedule(cron);
  const [advanced, setAdvanced] = useState(() => !simple);
  if (!cronField || !zoneField) return null;
  const setSchedule = (time: string, days: number[]) => {
    const [hour, minute] = time.split(":");
    if (!hour || !minute) return;
    onChange("cron", `${Number(minute)} ${Number(hour)} * * ${days.length ? days.join(",") : "*"}`);
  };

  return (
    <div className="flex flex-col gap-3">
      {advanced || !simple ? (
        <Field schema={cronField} name="cron" value={cron} onChange={(value) => onChange("cron", value)} />
      ) : (
        <>
          <label className="flex flex-col gap-1 font-medium">
            Repeats
            <select className="field" value={simple.days.length ? "weekly" : "daily"} onChange={(event) => setSchedule(simple.time, event.target.value === "daily" ? [] : [1])}>
              <option value="daily">Every day</option>
              <option value="weekly">Selected weekdays</option>
            </select>
          </label>
          {!!simple.days.length && (
            <div className="flex flex-wrap gap-1" role="group" aria-label="Weekdays">
              {DAYS.map((label, day) => {
                const selected = simple.days.includes(day);
                return (
                  <button
                    key={day}
                    type="button"
                    className={selected ? "btn-primary" : "btn"}
                    aria-pressed={selected}
                    disabled={selected && simple.days.length === 1}
                    onClick={() => setSchedule(simple.time, selected ? simple.days.filter((item) => item !== day) : [...simple.days, day].sort())}
                  >{label}</button>
                );
              })}
            </div>
          )}
          <div className="flex flex-col gap-1">
            <label htmlFor={id} className="font-medium">Time</label>
            <input id={id} className="field" type="time" required value={simple.time} onChange={(event) => setSchedule(event.target.value, simple.days)} />
          </div>
        </>
      )}
      <Field schema={zoneField} name="timezone" value={config.timezone ?? zoneField.default ?? "local"} onChange={(value) => onChange("timezone", value)} />
      {simple && (
        <button className="btn self-start" type="button" onClick={() => setAdvanced(!advanced)}>
          {advanced ? "Use days and time" : "Advanced: cron"}
        </button>
      )}
    </div>
  );
}
