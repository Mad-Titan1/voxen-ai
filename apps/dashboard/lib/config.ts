/** Product name in one place so it can change. */
export const APP_NAME = process.env.NEXT_PUBLIC_APP_NAME ?? "Voxen";

/** Rust API base URL, used by server components. */
export const API_BASE_URL = process.env.API_BASE_URL ?? "http://localhost:8080";
