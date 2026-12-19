import type { NextConfig } from "next";

/** Where the Rust API runs. The browser never talks to it directly: everything goes through `/backend`. */
const API_BASE_URL = process.env.API_BASE_URL ?? "http://localhost:8080";

const nextConfig: NextConfig = {
  cacheComponents: true,
  partialPrefetching: true,
  turbopack: {
    rules: {
      "*.css": {
        loaders: ["@tailwindcss/turbopack"],
        as: "*.css",
      },
    },
  },
  // Same-origin API: the session cookie stays HttpOnly and SameSite=Lax, and there is no CORS.
  rewrites() {
    return [
      { source: "/backend/:path*", destination: `${API_BASE_URL}/:path*` },
      // Google sends people back here after sign-in; the API finishes it and sets the cookie.
      { source: "/auth/google/:path*", destination: `${API_BASE_URL}/auth/google/:path*` },
    ];
  },
};

export default nextConfig;
