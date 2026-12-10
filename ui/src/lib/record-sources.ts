import type { RecordSource } from "./types";

/** What people see for a record's source, everywhere in Records and
 * Overview (#288). The stored values (`page`, `practice`, …) are unchanged,
 * and CSV exports keep them. */
export const RECORD_SOURCE_LABEL: Record<RecordSource, string> = {
  page: "Guest submission",
  practice: "Practice submission",
  workflow: "Added by a workflow",
  import: "Imported",
};

/** A record's source as shown: its friendly label, or the stored value for
 * a source this version doesn't know. */
export function recordSourceLabel(source: string): string {
  return RECORD_SOURCE_LABEL[source as RecordSource] ?? source;
}
