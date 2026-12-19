import { APP_NAME } from "@/lib/config";

export default function AuthLayout({ children }: LayoutProps<"/">) {
  return (
    <main className="flex min-h-screen items-center justify-center bg-zinc-50 p-4">
      <div className="w-full max-w-sm">
        <div className="mb-6 text-center text-2xl font-semibold text-emerald-800">{APP_NAME}</div>
        <div className="rounded-xl bg-white p-6 shadow-sm ring-1 ring-zinc-200">{children}</div>
      </div>
    </main>
  );
}
