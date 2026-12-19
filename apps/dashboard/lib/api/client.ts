import createClient from "openapi-fetch";

import type { components, paths } from "./schema";

export type Schemas = components["schemas"];

/** Typed client for the Voxen API (types generated from its OpenAPI document by `make api-types`). */
export const api = createClient<paths>({
  baseUrl: "/backend",
  credentials: "same-origin",
  headers: { "x-requested-with": "voxen" },
});

/** Raw URL for links and downloads (PDF, CSV, audio). */
export function backendUrl(path: string): string {
  return `/backend${path}`;
}

export class ApiError extends Error {
  constructor(
    public status: number,
    public code: string,
    message: string,
  ) {
    super(message);
  }
}

interface ErrorBody {
  error?: string;
  say?: string;
}

/** Unwraps an openapi-fetch result: returns the data or throws an `ApiError` with a readable message. */
export async function ok<T>(
  p: Promise<{ data?: T; error?: unknown; response: Response }>,
): Promise<T> {
  const { data, error, response } = await p;
  if (response.ok) {
    return data as T;
  }
  const body = (error ?? {}) as ErrorBody;
  const code = body.error ?? String(response.status);
  const message =
    response.status === 500
      ? "Something went wrong on our side. Try again, and tell us if it keeps happening."
      : (body.say ?? body.error ?? `Request failed (${response.status})`);
  if (response.status === 401 && typeof window !== "undefined" && !window.location.pathname.startsWith("/login")) {
    // A full reload on purpose: it drops everything cached for the previous session or business.
    // eslint-disable-next-line @next/next/no-location-assign-relative-destination
    window.location.assign("/login");
  }
  throw new ApiError(response.status, code, message);
}
