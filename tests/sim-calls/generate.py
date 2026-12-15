"""Writes the scripted callers in this folder from the seeded test supplier.

Run through `make sim-generate` (fresh database, then this script). The output
is committed, so the scripts only change when someone regenerates them on
purpose. Every expectation here comes from the written business rules
(docs/BUILD_PROMPT.md), not from running the API.
"""

from __future__ import annotations

import os
import random
import re
import sys
from collections import defaultdict
from dataclasses import dataclass
from pathlib import Path
from typing import Any
from uuid import UUID

import psycopg
import yaml

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "apps" / "voice-agent" / "src"))
from voice_agent.sim.oracle import PriceOracle, round_half_away

HERE = Path(__file__).resolve().parent
SUPPLIER = UUID("00000000-0000-4000-8000-000000000001")
LARGE_ORDER_CENTS = 5_000_000
rng = random.Random(20261215)  # noqa: S311 - test data, not security

DIGITS = {
    "one": "1", "two": "2", "three": "3", "four": "4", "five": "5", "six": "6", "seven": "7",
    "eight": "8", "nine": "9", "ten": "10", "twelve": "12", "twenty": "20", "fifty": "50",
}  # fmt: skip
UNITS = {"litre": "l", "kilo": "kg", "gram": "g", "ml": "ml"}
DIGIT_WORDS = ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine"]


@dataclass
class Product:
    id: UUID
    sku: str
    description: str
    available: int
    vat: bool
    names: dict[str, list[str]]


@dataclass
class Contact:
    phone: str
    language: str
    account_id: UUID
    account_code: str
    payment_type: str
    headroom: int  # credit limit minus balance, cents
    overdue: int


def load(conn: psycopg.Connection[Any]) -> tuple[list[Product], list[Contact], dict[str, list[str]]]:
    rows = conn.execute(
        """select p.id, p.sku, p.description, p.vat_applicable,
                  coalesce((select sum(on_hand - reserved) from stock_levels s where s.product_id = p.id), 0)
           from products p where p.active and p.supplier_id = %s order by p.sku""",
        (SUPPLIER,),
    ).fetchall()
    # Only phrases that mean exactly one product, so the caller's intent is clear.
    phrase_rows = conn.execute(
        """select n.product_id, n.language, n.phrase from product_spoken_names n
           where n.approved and n.phrase in (
             select phrase from product_spoken_names where approved group by phrase
             having count(distinct product_id) = 1)
           order by n.phrase"""
    ).fetchall()
    names: dict[UUID, dict[str, list[str]]] = defaultdict(lambda: defaultdict(list))
    for pid, lang, phrase in phrase_rows:
        names[pid][lang].append(phrase)
    products = [
        Product(pid, sku, desc, int(avail), vat, dict(names[pid])) for pid, sku, desc, vat, avail in rows
    ]
    crow = conn.execute(
        """select c.phone_e164, c.preferred_language, a.id, a.account_code, a.payment_type,
                  a.credit_limit_cents - a.balance_cents, a.overdue_cents
           from customer_contacts c join customer_accounts a on a.id = c.customer_account_id
           where c.can_order and c.phone_e164 is not null and a.status = 'active'
           order by c.phone_e164"""
    ).fetchall()
    contacts = [Contact(*r) for r in crow]
    subs: dict[str, list[str]] = defaultdict(list)
    for sku, sub in conn.execute(
        """select p.sku, s2.sku from substitutions s join products p on p.id = s.product_id
           join products s2 on s2.id = s.substitute_product_id order by s.rank, s2.sku"""
    ).fetchall():
        subs[sku].append(sub)
    return products, contacts, subs


def spell_code(sku: str, style: int) -> str:
    letters = re.match(r"[A-Za-z]+", sku)
    prefix = letters.group(0) if letters else ""
    digits = sku[len(prefix) :]
    if style == 0:
        return f"{prefix} {digits}"
    if style == 1:
        return " ".join(prefix) + " " + " ".join(DIGIT_WORDS[int(d)] for d in digits)
    if style == 2:
        said = " ".join(DIGIT_WORDS[int(d)] for d in digits).replace("zero zero", "double oh")
        return " ".join(prefix) + " " + said
    return sku.lower()


def stt_style(phrase: str) -> str:
    """What speech-to-text often writes: digits and short units ("coke 2l")."""
    words = phrase.split()
    out: list[str] = []
    for i, w in enumerate(words):
        if w in DIGITS and i + 1 < len(words) and words[i + 1] in UNITS:
            out.append(DIGITS[w] + UNITS[words[i + 1]])
        elif i > 0 and words[i - 1] in DIGITS and w in UNITS:
            continue
        else:
            out.append(DIGITS.get(w, w))
    return " ".join(out)


class Writer:
    def __init__(self) -> None:
        self.count: dict[str, int] = defaultdict(int)
        self.written: list[Path] = []

    def add(self, category: str, data: dict[str, Any]) -> None:
        self.count[category] += 1
        sid = f"{category}-{self.count[category]:03d}"
        doc = {"id": sid, "category": category, **data}
        path = HERE / category / f"{sid}.yaml"
        path.parent.mkdir(exist_ok=True)
        path.write_text(yaml.safe_dump(doc, sort_keys=False, allow_unicode=True), encoding="utf-8")
        self.written.append(path)


def line(sku: str, qty: int) -> dict[str, Any]:
    return {"sku": sku, "qty": qty}


def main() -> None:
    db = os.environ.get("DATABASE_URL", "postgres://voxen:voxen@localhost:5432/voxen")
    conn = psycopg.connect(db, autocommit=True)
    products, contacts, subs = load(conn)
    oracle = PriceOracle(db, SUPPLIER)
    by_sku = {p.sku: p for p in products}

    generated = {"spoken-names", "stt-digits", "afrikaans", "isizulu", "mixed-language", "product-codes",
                 "changes", "out-of-stock", "credit-hold", "cash-on-delivery", "unknown-caller", "usual-order",
                 "misunderstood", "large-order", "price-check"}  # fmt: skip
    for old in HERE.glob("*/*.yaml"):
        if old.parent.name in generated:
            old.unlink()
    w = Writer()

    in_stock = [p for p in products if p.available >= 12]
    named_en = [p for p in in_stock if p.names.get("en-ZA")]
    good = [c for c in contacts if c.overdue == 0 and c.payment_type == "account" and c.headroom > 2_000_000]
    cod = [c for c in contacts if c.payment_type == "cod"]
    overdue = [c for c in contacts if c.overdue > 0]
    en_callers = [c for c in good if c.language == "en-ZA"]

    def caller_price(c: Contact | None, p: Product, qty: int, verified: bool = True) -> int:
        unit = oracle.unit_price(p.id, qty, c.account_id if c else None, verified)
        excl = unit * qty
        return excl + (round_half_away(excl * 1500, 10_000) if p.vat else 0)

    def pick(pool: list[Product], n: int) -> list[Product]:
        return rng.sample(pool, n)

    def qty() -> int:
        return rng.choice([1, 2, 2, 3, 4, 5, 6, 10, 12])

    def order(c: Contact | None, items: list[tuple[Product, str, int]], **extra: Any) -> dict[str, Any]:  # noqa: ANN401
        return {
            "caller": c.phone if c else None,
            "language": c.language if c else "en-ZA",
            "steps": [{"say": said, "qty": q, "want": p.sku} for p, said, q in items],
            **extra,
        }

    # Customers reserved for usual-order scripts, so other scripts don't change their history.
    usual_callers: list[Contact] = []
    for c in good:
        if c.account_id in {u.account_id for u in usual_callers}:
            continue
        rows = conn.execute(
            """with recent as (
                 select id from orders where customer_account_id = %s and status not in ('draft','cancelled')
                 order by created_at desc limit 6)
               select p.sku, (percentile_disc(0.5) within group (order by l.qty))::int
               from order_lines l join recent r on r.id = l.order_id join products p on p.id = l.product_id
               group by p.sku having count(distinct l.order_id) * 2 >= (select count(*) from recent)""",
            (c.account_id,),
        ).fetchall()
        total = sum(caller_price(c, by_sku[s], q) for s, q in rows)
        if (
            rows
            and all(by_sku[s].available >= q for s, q in rows)
            and total < min(LARGE_ORDER_CENTS, c.headroom)
            and len(usual_callers) < 10
        ):
            usual_callers.append(c)
            w.add(
                "usual-order",
                {
                    "description": "Regular customer asks for 'the usual'",
                    "caller": c.phone,
                    "language": c.language,
                    "steps": [{"usual": True}],
                    "expect": {"outcome": "awaiting_confirmation", "lines": [line(s, q) for s, q in rows]},
                },
            )
    usual_ids = {c.account_id for c in usual_callers}
    good = [c for c in good if c.account_id not in usual_ids]
    en_callers = [c for c in good if c.language == "en-ZA"]
    af_callers = [c for c in good if c.language == "af-ZA"] or en_callers
    zu_callers = [c for c in good if c.language == "zu-ZA"] or en_callers

    def safe_items(c: Contact, items: list[tuple[Product, str, int]]) -> bool:
        return sum(caller_price(c, p, q) for p, _, q in items) < min(LARGE_ORDER_CENTS, c.headroom)

    def plain(category: str, n: int, lang: str, callers: list[Contact], how: str) -> None:
        made = 0
        pool = [p for p in in_stock if p.names.get(lang)]
        while made < n:
            c = rng.choice(callers)
            k = rng.randint(1, 4)
            items: list[tuple[Product, str, int]] = []
            for p in pick(pool, k):
                phrase = rng.choice(p.names[lang])
                if how == "stt":
                    phrase = stt_style(phrase)
                elif how == "mixed":
                    other = rng.choice([x for x in ("en-ZA", "af-ZA", "zu-ZA") if p.names.get(x)])
                    phrase = rng.choice(p.names[other])
                items.append((p, phrase, qty()))
            if not safe_items(c, items):
                continue
            data = order(c, items)
            data["description"] = f"{len(items)} products, {how} names"
            data["expect"] = {
                "outcome": "awaiting_confirmation",
                "lines": [line(p.sku, q) for p, _, q in items],
            }
            w.add(category, data)
            made += 1

    plain("spoken-names", 40, "en-ZA", en_callers, "slang")
    plain("stt-digits", 20, "en-ZA", en_callers, "stt")
    plain("afrikaans", 20, "af-ZA", af_callers, "slang")
    plain("isizulu", 20, "zu-ZA", zu_callers, "slang")
    plain("mixed-language", 15, "en-ZA", good, "mixed")

    # Product codes, spelled the ways people say them.
    made = 0
    while made < 25:
        c = rng.choice(en_callers)
        items = [
            (p, spell_code(p.sku, (made + j) % 4), qty())
            for j, p in enumerate(pick(in_stock, rng.randint(1, 3)))
        ]
        if not safe_items(c, items):
            continue
        made += 1
        data = order(c, items)
        data["description"] = "Caller reads product codes off their stock sheet"
        data["expect"] = {"outcome": "awaiting_confirmation", "lines": [line(p.sku, q) for p, _, q in items]}
        w.add("product-codes", data)

    # Changes: quantity changes and removals before submitting.
    i = 0
    while i < 25:
        c = rng.choice(en_callers)
        ps = pick(named_en, 3)
        items = [(p, rng.choice(p.names["en-ZA"]), qty()) for p in ps]
        if not safe_items(c, items):
            continue
        i += 1
        data = order(c, items)
        expected = {p.sku: q for p, _, q in items}
        if i % 2 == 0:
            n = rng.randint(1, 3)
            new_qty = rng.choice([1, 3, 7, 11])
            if not safe_items(
                c, [(p, "", new_qty if j == n - 1 else q) for j, (p, _, q) in enumerate(items)]
            ):
                i -= 1
                continue
            data["steps"].append({"change_line": n, "qty": new_qty})
            expected[ps[n - 1].sku] = new_qty
            data["description"] = f"Caller changes the quantity on line {n}"
        else:
            n = rng.randint(1, 3)
            data["steps"].append({"remove_line": n})
            del expected[ps[n - 1].sku]
            data["description"] = f"Caller takes line {n} off the order"
        data["expect"] = {
            "outcome": "awaiting_confirmation",
            "lines": [line(s, q) for s, q in expected.items()],
        }
        w.add("changes", data)

    # Out of stock: the agent offers a substitute when there is one; some callers take it.
    cases: list[tuple[Product, int, str | None]] = []
    for p in products:
        if not p.names.get("en-ZA"):
            continue
        q = p.available + 1
        sub = next((s for s in subs.get(p.sku, []) if by_sku[s].available >= q), None)
        if sub is not None and q <= 200:
            cases.append((p, q, sub))  # more than we have, substitute available: caller takes it
        elif p.available <= 0:
            cases.append((p, rng.choice([1, 2, 5]), None))  # none left, nothing similar: caller declines
    accepts = [x for x in cases if x[2]][:8]
    declines = [x for x in cases if not x[2]][:8]
    for p, q, sub_sku in accepts + declines:
        c = rng.choice(en_callers)
        step: dict[str, Any] = {"say": rng.choice(p.names["en-ZA"]), "qty": q, "want": p.sku}
        if sub_sku:
            step["accept_substitute"] = True
        other = rng.choice([x for x in named_en if x.sku not in (p.sku, sub_sku)])
        oq = qty()
        expected = [line(other.sku, oq)] + ([line(sub_sku, q)] if sub_sku else [])
        if sub_sku and caller_price(c, by_sku[sub_sku], q) + caller_price(c, other, oq) >= c.headroom:
            continue
        w.add(
            "out-of-stock",
            {
                "description": "Not enough stock; caller "
                + ("takes the substitute" if sub_sku else "hears it's out and carries on"),
                "caller": c.phone,
                "language": c.language,
                "steps": [step, {"say": rng.choice(other.names["en-ZA"]), "qty": oq, "want": other.sku}],
                "expect": {"outcome": "awaiting_confirmation", "lines": expected},
            },
        )

    # Credit: overdue accounts are held; orders over the credit limit are held.
    for i in range(8):
        c = overdue[i % len(overdue)]
        items = [(p, rng.choice(p.names["en-ZA"]), qty()) for p in pick(named_en, 2)]
        data = order(c, items, description="Account has overdue invoices: order is held for staff")
        data["expect"] = {
            "outcome": "on_hold",
            "hold_reason": "overdue",
            "lines": [line(p.sku, q) for p, _, q in items],
        }
        w.add("credit-hold", data)
    tight = sorted(
        (
            c
            for c in contacts
            if c.payment_type == "account" and c.overdue == 0 and 0 < c.headroom < 2_000_000
        ),
        key=lambda c: c.headroom,
    )
    for c in tight[:6]:
        p = max(named_en, key=lambda x: oracle.unit_price(x.id, 1, c.account_id, True))
        q = 1
        while caller_price(c, p, q) <= c.headroom and q < p.available:
            q += 1
        if caller_price(c, p, q) <= c.headroom or caller_price(c, p, q) >= LARGE_ORDER_CENTS:
            continue
        data = order(
            c, [(p, rng.choice(p.names["en-ZA"]), q)], description="Order goes over the credit limit"
        )
        data["expect"] = {"outcome": "on_hold", "hold_reason": "credit", "lines": [line(p.sku, q)]}
        w.add("credit-hold", data)

    # Cash on delivery customers are never held for credit.
    for c in cod[:6]:
        items = [(p, rng.choice(p.names["en-ZA"]), qty()) for p in pick(named_en, 2)]
        data = order(c, items, description="Cash-on-delivery customer orders")
        data["expect"] = {"outcome": "awaiting_confirmation", "lines": [line(p.sku, q) for p, _, q in items]}
        w.add("cash-on-delivery", data)

    # Unknown numbers: the order is taken but held until staff check it.
    accounts = conn.execute(
        "select account_code from customer_accounts where not (id = any(%s)) order by account_code",
        (list(usual_ids),),
    ).fetchall()
    for i in range(14):
        number = f"+2782{9000000 + i:07d}" if i % 3 else None
        items = [(p, rng.choice(p.names["en-ZA"]), qty()) for p in pick(named_en, rng.randint(1, 3))]
        data = order(None, items, description="Number not on any account")
        data["caller"] = number
        if i % 2 == 0:
            data["account_code"] = accounts[i % len(accounts)][0]
            data["description"] = "Number not on the account; caller gives the account code"
        if sum(caller_price(None, p, q, verified=False) for p, _, q in items) >= LARGE_ORDER_CENTS:
            continue
        data["expect"] = {
            "outcome": "on_hold",
            "hold_reason": "unverified",
            "lines": [line(p.sku, q) for p, _, q in items],
        }
        w.add("unknown-caller", data)

    # Two misunderstandings in a row: hand off to a person.
    nonsense = ["the blue thing for the floor", "you know, the stuff from last time", "uhm the big one",
                "that one the boss likes", "zzz qqq", "the special box"]  # fmt: skip
    for i, n in enumerate(nonsense):
        c = rng.choice(en_callers)
        steps: list[dict[str, Any]] = []
        if i % 2:
            p = rng.choice(named_en)
            steps.append({"say": rng.choice(p.names["en-ZA"]), "qty": 2, "want": p.sku})
        steps.append({"say": n, "qty": 1, "want": None, "alt_say": "the other thing"})
        w.add(
            "misunderstood",
            {
                "description": "Agent can't work out the product twice: hands the call to a person",
                "caller": c.phone,
                "language": c.language,
                "steps": steps,
                "expect": {"outcome": "handoff", "handoff_reason": "misunderstood"},
            },
        )

    # Very large orders become a quote request for a person.
    big = sorted(in_stock, key=lambda p: -oracle.unit_price(p.id, 1, None, False))[:10]
    for i in range(5):
        c = good[i]
        p = big[i]
        q = 1
        while caller_price(c, p, q) <= LARGE_ORDER_CENTS and q < p.available:
            q = q * 2
        if caller_price(c, p, q) <= LARGE_ORDER_CENTS:
            continue
        data = order(c, [(p, spell_code(p.sku, 0), q)], description="Very large order: hand off for a quote")
        data["expect"] = {"outcome": "handoff", "handoff_reason": "large_order"}
        w.add("large-order", data)

    # Price questions: the quoted price must match the price list exactly.
    for _ in range(10):
        c = rng.choice(en_callers)
        p = rng.choice(named_en)
        w.add(
            "price-check",
            {
                "description": "Caller only asks what something costs",
                "caller": c.phone,
                "language": c.language,
                "steps": [{"ask_price": rng.choice(p.names["en-ZA"]), "want": p.sku}],
                "end": "hang_up",
                "expect": {"outcome": "no_order"},
            },
        )

    print(f"Wrote {len(w.written)} scripts:")
    for cat, n in sorted(w.count.items()):
        print(f"  {cat:<20} {n}")
    oracle.close()


if __name__ == "__main__":
    main()
