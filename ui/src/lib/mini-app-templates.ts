// The built-in mini app templates (docs/MINI-APPS-PLAN.md, Phase 2), as
// **New mini app**'s gallery offers them. `crates/flow-app` keeps the same
// list in `mini_app_templates.json` for the CLI and `flow-server`;
// `ui/tests/mini-app-templates.test.mjs` checks the two match.
import type { JsonValue, MiniAppSettings } from "./types";

/** A new app's settings, as the Rust side defaults them. */
export const DEFAULT_SETTINGS: MiniAppSettings = {
  description: "",
  submitLabel: "Submit",
  thanks: "Thanks, your answers were sent. Your confirmation number is {{confirmation}}.",
  respond: "right away",
  accessCode: "",
  maxPerMinute: 0,
  confirmation: { prefix: "", style: "random" },
  event: { mode: "none", eventId: null, eventIds: [], whenFull: "tell", carryOver: true },
  countBy: null,
  people: { matchBy: "email", customerId: false },
  gate: { listId: null, message: "" },
};

export interface TemplateSpec {
  id: string;
  name: string;
  description: string;
  fields: JsonValue[];
  /** What differs from a new app's settings. */
  settings: Partial<MiniAppSettings>;
}

export const BUILTIN_TEMPLATES: TemplateSpec[] = [
  {
    id: "rsvp",
    name: "RSVP",
    description: "Guests sign up for one of your events, with how many are coming.",
    fields: [
      { label: "Patron name", name: "patron_name", type: "text", required: true, placeholder: "Ada Lovelace" },
      { label: "Email", name: "email", type: "email", required: true },
      { label: "Contact number", name: "contact_number", type: "phone" },
      { label: "Event date", name: "event", type: "event", required: true },
      { label: "Guests", name: "guests", type: "number", help: "People coming with you" },
    ],
    settings: {
      description: "Tell us you're coming.",
      submitLabel: "RSVP",
      thanks: "Thanks! Your confirmation number is {{confirmation}}.",
      event: { mode: "guest_picks", eventId: null, eventIds: [], whenFull: "tell", carryOver: true },
      countBy: "guests",
    },
  },
  {
    id: "contact",
    name: "Contact",
    description: "A message box: name, email and what they want to tell you.",
    fields: [
      { label: "Name", name: "name", type: "text", required: true },
      { label: "Email", name: "email", type: "email", required: true },
      { label: "Phone", name: "phone", type: "phone" },
      { label: "Message", name: "message", type: "long_text", required: true },
    ],
    settings: {
      description: "Send us a message and we'll get back to you.",
      submitLabel: "Send",
      thanks: "Thanks, we got your message. Your reference is {{confirmation}}.",
    },
  },
  {
    id: "event_signup",
    name: "Event sign-up",
    description: "Sign-ups for one event, with seats taken from its quota.",
    fields: [
      { label: "Name", name: "name", type: "text", required: true },
      { label: "Email", name: "email", type: "email", required: true },
      { label: "Organisation", name: "organisation", type: "text" },
      {
        label: "How did you hear about it?",
        name: "heard_from",
        type: "select",
        options: "A friend\nEmail\nSocial media\nOther",
      },
    ],
    settings: {
      description: "Save your place.",
      submitLabel: "Sign up",
      thanks: "You're signed up for {{event.name}} on {{event.starts}}. Your confirmation number is {{confirmation}}.",
      event: { mode: "one", eventId: null, eventIds: [], whenFull: "tell", carryOver: true },
    },
  },
  {
    id: "bug_report",
    name: "Bug report",
    description: "What went wrong, how bad it is, and how to see it again.",
    fields: [
      { label: "Summary", name: "summary", type: "text", required: true },
      { label: "What happened?", name: "what_happened", type: "long_text", required: true },
      { label: "Steps to see it again", name: "steps", type: "long_text", placeholder: "1. Open…" },
      {
        label: "How bad is it?",
        name: "severity",
        type: "select",
        required: true,
        options: "Blocks my work\nAnnoying\nMinor",
      },
      { label: "Where", name: "page", type: "url", help: "The page it happened on, if any" },
      { label: "Your email", name: "email", type: "email", help: "So we can ask you more" },
    ],
    settings: {
      description: "Tell us what went wrong.",
      submitLabel: "Report",
      thanks: "Thanks for the report. Its number is {{confirmation}}.",
      confirmation: { prefix: "BUG", style: "in_order" },
    },
  },
  {
    id: "feedback",
    name: "Feedback",
    description: "A rating and a few words on what to keep and what to change.",
    fields: [
      { label: "How was it?", name: "rating", type: "rating", required: true },
      { label: "What did you like?", name: "liked", type: "long_text" },
      { label: "What could be better?", name: "better", type: "long_text" },
      { label: "May we contact you about it?", name: "may_contact", type: "checkbox" },
      { label: "Email", name: "email", type: "email" },
    ],
    settings: { description: "We read every answer.", submitLabel: "Send feedback", thanks: "Thanks for telling us." },
  },
];

/** A template's settings, filled in from a new app's. */
export function templateSettings(settings: Partial<MiniAppSettings>): MiniAppSettings {
  return {
    ...DEFAULT_SETTINGS,
    ...settings,
    confirmation: { ...DEFAULT_SETTINGS.confirmation, ...settings.confirmation },
    event: { ...DEFAULT_SETTINGS.event, ...settings.event },
  };
}
