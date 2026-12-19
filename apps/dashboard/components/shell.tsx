"use client";

import Link from "next/link";
import { usePathname, useRouter } from "next/navigation";
import { createContext, useContext, useEffect, useState, type ReactNode } from "react";

import { api, ok, type Schemas } from "@/lib/api/client";
import { APP_NAME } from "@/lib/config";
import { useApi } from "@/lib/use-api";

import { Loading } from "./ui";

type Me = Schemas["Me"];

const MeContext = createContext<Me | null>(null);

/** The signed-in person (only inside the dashboard shell). */
export function useMe(): Me {
  const me = useContext(MeContext);
  if (!me) throw new Error("useMe outside the dashboard");
  return me;
}

/** True when the person's role at this business is one of `roles` (owners and admins always are). */
export function useCan(...roles: string[]): boolean {
  const role = useMe().supplier?.role ?? "";
  return role === "owner" || role === "admin" || roles.includes(role);
}

const NAV = [
  { href: "/", label: "Today" },
  { href: "/orders", label: "Orders" },
  { href: "/calls", label: "Calls" },
  { href: "/customers", label: "Customers" },
  { href: "/products", label: "Products" },
  { href: "/invoices", label: "Invoices" },
  { href: "/tasks", label: "Tasks" },
  { href: "/reports", label: "Reports" },
  { href: "/settings", label: "Settings" },
];

function NavLinks({ onClick }: { onClick?: () => void }) {
  const path = usePathname();
  return (
    <>
      {NAV.map((n) => {
        const active = n.href === "/" ? path === "/" : path.startsWith(n.href);
        return (
          <Link
            key={n.href}
            href={n.href}
            onClick={onClick}
            className={`rounded-lg px-3 py-2 text-sm font-medium ${active ? "bg-emerald-50 text-emerald-800" : "text-zinc-700 hover:bg-zinc-100"}`}
          >
            {n.label}
          </Link>
        );
      })}
    </>
  );
}

function SupplierSwitch({ me, onChange }: { me: Me; onChange: (m: Me) => void }) {
  if (me.suppliers.length < 2) {
    return <div className="truncate text-sm font-medium text-zinc-900">{me.supplier?.name}</div>;
  }
  return (
    <select
      aria-label="Business"
      className="w-full rounded-lg border-0 bg-zinc-50 px-2 py-1.5 text-sm ring-1 ring-zinc-200"
      value={me.supplier?.supplier_id ?? ""}
      onChange={async (e) => {
        const next = await ok(api.POST("/auth/switch-supplier", { body: { supplier_id: e.target.value } }));
        onChange(next);
        // A full reload on purpose: it drops everything cached for the previous session or business.
        // eslint-disable-next-line @next/next/no-location-assign-relative-destination
        window.location.assign("/");
      }}
    >
      {me.suppliers.map((s) => (
        <option key={s.supplier_id} value={s.supplier_id}>
          {s.name}
        </option>
      ))}
    </select>
  );
}

export function Shell({ children }: { children: ReactNode }) {
  const router = useRouter();
  const me = useApi(() => ok(api.GET("/auth/me")), "me");
  const [menu, setMenu] = useState(false);

  const next = me.data
    ? me.data.needs_second_factor
      ? "/login/code"
      : me.data.must_setup_2fa
        ? "/setup-2fa"
        : !me.data.supplier
          ? "/login?no_business=1"
          : null
    : null;

  useEffect(() => {
    if (next) router.replace(next);
  }, [next, router]);

  if (me.error) {
    return <Loading label="Signing you in…" />;
  }
  if (!me.data || next) {
    return <Loading />;
  }
  const signOut = async () => {
    await api.POST("/auth/logout");
    // A full reload on purpose: it drops everything cached for the previous session or business.
    // eslint-disable-next-line @next/next/no-location-assign-relative-destination
    window.location.assign("/login");
  };

  return (
    <MeContext.Provider value={me.data}>
      <div className="flex min-h-screen flex-col bg-zinc-50 md:flex-row">
        <aside className="hidden w-56 shrink-0 flex-col gap-1 border-r border-zinc-200 bg-white p-3 md:flex">
          <div className="mb-3 px-3 pt-2">
            <div className="text-lg font-semibold text-emerald-800">{APP_NAME}</div>
            <SupplierSwitch me={me.data} onChange={me.set} />
            <div className="text-xs text-zinc-500 capitalize">{me.data.supplier?.role}</div>
          </div>
          <NavLinks />
          {me.data.is_platform_admin ? (
            <Link href="/admin" className="rounded-lg px-3 py-2 text-sm font-medium text-violet-800 hover:bg-violet-50">
              Founder admin
            </Link>
          ) : null}
          <div className="mt-auto border-t border-zinc-100 px-3 pt-3 text-xs text-zinc-500">
            <div className="truncate">{me.data.email}</div>
            <button className="mt-1 text-zinc-700 underline" onClick={signOut}>
              Sign out
            </button>
          </div>
        </aside>
        <header className="flex items-center justify-between border-b border-zinc-200 bg-white px-4 py-3 md:hidden">
          <div>
            <div className="font-semibold text-emerald-800">{APP_NAME}</div>
            <div className="text-xs text-zinc-600">{me.data.supplier?.name}</div>
          </div>
          <button className="rounded-lg px-3 py-2 text-sm ring-1 ring-zinc-300" onClick={() => setMenu(!menu)} aria-expanded={menu}>
            Menu
          </button>
        </header>
        {menu ? (
          <nav className="flex flex-col gap-1 border-b border-zinc-200 bg-white p-3 md:hidden">
            <SupplierSwitch me={me.data} onChange={me.set} />
            <NavLinks onClick={() => setMenu(false)} />
            <button className="px-3 py-2 text-left text-sm text-zinc-700" onClick={signOut}>
              Sign out
            </button>
          </nav>
        ) : null}
        <main className="min-w-0 flex-1 p-4 sm:p-6 lg:p-8">{children}</main>
      </div>
    </MeContext.Provider>
  );
}
