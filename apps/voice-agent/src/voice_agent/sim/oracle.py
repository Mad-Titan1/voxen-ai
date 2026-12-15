"""An independent price and VAT calculator, written separately from the Rust API.

The sim compares every price and total the API returns with this one. Any
difference counts as a wrong price, and the target is zero.
"""

from __future__ import annotations

from dataclasses import dataclass
from datetime import UTC, datetime
from uuid import UUID

import psycopg

VAT_BP = 1500


def round_half_away(numerator: int, denominator: int) -> int:
    q, r = divmod(abs(numerator), denominator)
    if r * 2 >= denominator:
        q += 1
    return q if numerator >= 0 else -q


@dataclass(frozen=True)
class OracleLine:
    product_id: UUID
    qty: int
    unit_excl: int
    vat_applicable: bool


@dataclass(frozen=True)
class OracleTotals:
    subtotal: int
    vat: int
    total: int


class PriceOracle:
    def __init__(self, database_url: str, supplier_id: UUID) -> None:
        self._conn = psycopg.connect(database_url, autocommit=True)
        self._supplier = supplier_id

    def close(self) -> None:
        self._conn.close()

    def _price_list(self, customer_account_id: UUID | None, verified: bool) -> UUID:
        if verified and customer_account_id is not None:
            row = self._conn.execute(
                "select price_list_id from customer_accounts where id = %s", (customer_account_id,)
            ).fetchone()
            if row and row[0] is not None:
                return row[0]
        row = self._conn.execute(
            "select id from price_lists where supplier_id = %s and is_default", (self._supplier,)
        ).fetchone()
        if row is None:
            raise LookupError("no default price list")
        return row[0]

    def product_id(self, sku: str) -> UUID | None:
        row = self._conn.execute(
            "select id from products where supplier_id = %s and sku = %s", (self._supplier, sku)
        ).fetchone()
        return row[0] if row else None

    def vat_applicable(self, product_id: UUID) -> bool:
        row = self._conn.execute(
            "select vat_applicable from products where id = %s", (product_id,)
        ).fetchone()
        return bool(row and row[0])

    def unit_price(self, product_id: UUID, qty: int, customer_account_id: UUID | None, verified: bool) -> int:
        plist = self._price_list(customer_account_id, verified)
        tiers = self._conn.execute(
            "select min_qty, price_excl_vat_cents from price_list_items"
            " where price_list_id = %s and product_id = %s",
            (plist, product_id),
        ).fetchall()
        eligible = [(m, p) for m, p in tiers if m <= qty]
        if not eligible:
            raise LookupError(f"no price for {product_id} x{qty}")
        base = max(eligible)[1]
        now = datetime.now(UTC)
        special = self._conn.execute(
            "select discount_type, value from specials where product_id = %s"
            " and starts_at <= %s and ends_at > %s order by starts_at desc limit 1",
            (product_id, now, now),
        ).fetchone()
        if special is None:
            return base
        kind, value = special
        if kind == "percent_off_bp":
            price = base - round_half_away(base * value, 10_000)
        elif kind == "amount_off_cents":
            price = base - value
        elif kind == "fixed_price_cents":
            price = value
        else:
            return base
        return min(max(price, 0), base)

    @staticmethod
    def totals(lines: list[OracleLine]) -> OracleTotals:
        subtotal = sum(line.qty * line.unit_excl for line in lines)
        taxable = sum(line.qty * line.unit_excl for line in lines if line.vat_applicable)
        vat = round_half_away(taxable * VAT_BP, 10_000)
        return OracleTotals(subtotal, vat, subtotal + vat)


def format_rand(cents: int) -> str:
    """R1 234,56, the same display rule the dashboard and messages use."""
    sign = "-" if cents < 0 else ""
    rands, c = divmod(abs(cents), 100)
    groups = f"{rands:,}".replace(",", " ")
    return f"{sign}R{groups},{c:02d}"
