import { API_BASE_URL } from "@/lib/config";

/** Matches the `Health` schema in the API's OpenAPI document. Replaced by the generated client in phase 6. */
export interface Health {
  status: "ok" | "degraded";
  app: string;
  version: string;
  database: "ok" | "unreachable";
}

export async function getHealth(): Promise<Health | null> {
  try {
    const res = await fetch(`${API_BASE_URL}/health`, { cache: "no-store" });
    return (await res.json()) as Health;
  } catch {
    return null;
  }
}
