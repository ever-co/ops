// SPDX-License-Identifier: Apache-2.0
/**
 * Form helpers (ui-kit-spec §3 "Form helpers"). Decision: no client form library — forms are plain
 * HTML forms posted to SolidStart `action()`s (they work without JavaScript); the kit's fields take
 * an `error` string, and the API's problem+json (RFC 9457, api-spec §1.5) maps onto them here.
 */

/** The API's problem document (api-spec §1.5). */
export interface Problem {
  type?: string;
  title?: string;
  status?: number;
  detail?: string;
  code?: string;
  request_id?: string;
  errors?: Array<{ field?: string; code?: string; message?: string }>;
}

export interface FormErrors {
  /** Field name → the message to show under that field. */
  fields: Record<string, string>;
  /** Errors that belong to no field (shown above the form, `role="alert"`). */
  form: string[];
}

/** Maps a problem document to field and form errors; the first message per field wins. */
export function problemToFormErrors(problem: Problem | null | undefined): FormErrors {
  const out: FormErrors = { fields: {}, form: [] };
  if (!problem) return out;
  for (const e of problem.errors ?? []) {
    const message = e.message ?? e.code ?? "This value is not valid.";
    if (e.field && !(e.field in out.fields)) out.fields[e.field] = message;
    else if (!e.field) out.form.push(message);
  }
  if ((problem.errors?.length ?? 0) === 0)
    out.form.push(problem.detail ?? problem.title ?? "Something went wrong. Try again.");
  return out;
}
