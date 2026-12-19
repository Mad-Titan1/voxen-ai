"use client";

import { useRouter } from "next/navigation";
import QRCode from "qrcode";
import { useState } from "react";

import { Button, ErrorBox, Field, Input } from "@/components/ui";
import { api, ok, type Schemas } from "@/lib/api/client";
import { useAction } from "@/lib/use-api";

export default function Setup2faPage() {
  const [setup, setSetup] = useState<Schemas["TotpSetupRes"] & { qr: string }>();
  const [code, setCode] = useState("");
  const action = useAction();
  const router = useRouter();

  const start = () =>
    action.run(async () => {
      const res = await ok(api.POST("/auth/totp/setup"));
      const qr = await QRCode.toDataURL(res.otpauth_uri, { margin: 1, width: 220 });
      setSetup({ ...res, qr });
    });

  const enable = async (e: React.FormEvent) => {
    e.preventDefault();
    const me = await action.run(() => ok(api.POST("/auth/totp/enable", { body: { code: code.replace(/\s/g, "") } })));
    if (me) router.replace("/");
  };

  if (!setup) {
    return (
      <div className="space-y-4 text-sm">
        <h1 className="text-lg font-semibold">Turn on two-step sign-in</h1>
        <p className="text-zinc-600">
          Owners need a second step to protect customer and price data. Install an authenticator app (Google Authenticator, Microsoft
          Authenticator or similar) on your phone, then continue.
        </p>
        <ErrorBox>{action.error}</ErrorBox>
        <Button onClick={start} busy={action.busy} className="w-full">
          Continue
        </Button>
      </div>
    );
  }

  return (
    <form onSubmit={enable} className="space-y-4 text-sm">
      <h1 className="text-lg font-semibold">Scan this code</h1>
      {/* eslint-disable-next-line @next/next/no-img-element -- a data URL, nothing to optimise */}
      <img src={setup.qr} alt="QR code for your authenticator app" className="mx-auto size-[220px]" />
      <p className="text-zinc-600">
        Can&apos;t scan? Type this key into the app: <code className="break-all rounded bg-zinc-100 px-1">{setup.secret}</code>
      </p>
      <Field label="Then enter the 6-digit code it shows">
        <Input inputMode="numeric" autoComplete="one-time-code" required value={code} onChange={(e) => setCode(e.target.value)} />
      </Field>
      <ErrorBox>{action.error}</ErrorBox>
      <Button type="submit" busy={action.busy} className="w-full">
        Turn on
      </Button>
    </form>
  );
}
