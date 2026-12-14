//! Test data for the fake supplier "Mzansi Traders".
//!
//! Everything here is made up. The generator is deterministic (fixed random
//! seed), so every developer and every CI run gets the same data. It runs as
//! the schema owner, which is not subject to row-level security.

use std::collections::HashMap;
use std::fmt;

use chrono::{DateTime, Duration, FixedOffset, NaiveTime, TimeZone, Utc, Weekday};
use serde::Deserialize;
use sqlx::PgPool;
use uuid::Uuid;

use domain::{
    LineInput, PriceTier, RouteDay, compute_totals, next_delivery_date, unit_price_excl_vat,
};

/// Fixed id so links and tests can find the demo supplier.
pub const MZANSI_SUPPLIER_ID: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0001);

const PRODUCT_COUNT: usize = 200;
const CUSTOMER_COUNT: usize = 50;
const HISTORY_DAYS: i64 = 183;
const VAT_BP: i32 = 1500;
/// South Africa has no daylight saving: always UTC+2.
const SAST_SECONDS: i32 = 2 * 3600;

#[derive(Debug, Deserialize)]
struct Catalogue {
    sizes: HashMap<String, Phrases>,
    families: Vec<Family>,
}

#[derive(Debug, Deserialize, Clone)]
struct Phrases {
    en: String,
    af: String,
    zu: String,
}

#[derive(Debug, Deserialize)]
struct SpokenLists {
    en: Vec<String>,
    af: Vec<String>,
    zu: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct Family {
    brand: String,
    name: String,
    vat: bool,
    spoken: SpokenLists,
    /// `[size_key, pack_size, standard_price_excl_vat_cents]`
    variants: Vec<(String, String, i64)>,
}

/// One generated product before insert.
struct ProductRow {
    id: Uuid,
    family: usize,
    size_key: String,
    sku: String,
    description: String,
    brand: String,
    pack_size: String,
    unit: &'static str,
    vat: bool,
    standard_price: i64,
    spoken: Vec<(String, &'static str)>,
}

/// What the seed created, printed by `make seed`.
#[derive(Debug, Default)]
pub struct SeedSummary {
    pub products: usize,
    pub spoken_names: usize,
    pub customers: usize,
    pub contacts: usize,
    pub routes: usize,
    pub price_lists: usize,
    pub specials: usize,
    pub substitutions: usize,
    pub orders: usize,
    pub order_lines: usize,
}

impl fmt::Display for SeedSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "Seeded Mzansi Traders ({MZANSI_SUPPLIER_ID}):")?;
        writeln!(
            f,
            "  {} products, {} spoken names (en/af/zu)",
            self.products, self.spoken_names
        )?;
        writeln!(
            f,
            "  {} customers, {} contacts",
            self.customers, self.contacts
        )?;
        writeln!(
            f,
            "  {} routes, {} price lists, {} specials, {} substitutions",
            self.routes, self.price_lists, self.specials, self.substitutions
        )?;
        write!(
            f,
            "  {} past orders, {} order lines (6 months)",
            self.orders, self.order_lines
        )
    }
}

/// Small deterministic PRNG (SplitMix64), so seed data never changes between runs.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform in `0..n` (n > 0).
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
    fn range(&mut self, lo: i64, hi_inclusive: i64) -> i64 {
        let span = u64::try_from(hi_inclusive - lo + 1).unwrap_or(1);
        lo + i64::try_from(self.below(span)).unwrap_or(0)
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        let len = u64::try_from(items.len()).unwrap_or(1);
        &items[usize::try_from(self.below(len)).unwrap_or(0)]
    }
    fn uuid(&mut self) -> Uuid {
        let hi = u128::from(self.next());
        let lo = u128::from(self.next());
        // Set version 4 and RFC 4122 variant bits.
        let raw = (hi << 64 | lo) & !(0xF000_u128 << 64) | (0x4000_u128 << 64);
        Uuid::from_u128(raw & !(0xC000_u128 << 48) | (0x8000_u128 << 48))
    }
}

/// Deletes and recreates Mzansi Traders with all its test data.
///
/// # Errors
/// The catalogue is invalid or a database write failed.
#[allow(clippy::too_many_lines)]
pub async fn seed_mzansi(
    pool: &PgPool,
    catalogue_json: &str,
    now: DateTime<Utc>,
) -> anyhow::Result<SeedSummary> {
    let catalogue: Catalogue = serde_json::from_str(catalogue_json)?;
    let mut rng = Rng(0x5EED_2026);
    let mut summary = SeedSummary::default();
    let s = MZANSI_SUPPLIER_ID;
    let sast = FixedOffset::east_opt(SAST_SECONDS).ok_or_else(|| anyhow::anyhow!("bad offset"))?;
    let mut tx = pool.begin().await?;

    sqlx::query("delete from suppliers where id = $1")
        .bind(s)
        .execute(&mut *tx)
        .await?;
    sqlx::query("delete from users where email in ('owner@mzansi.test', 'founder@voxen.test')")
        .execute(&mut *tx)
        .await?;

    let settings = serde_json::json!({
        "hours": {"mon_fri": ["07:00", "17:00"], "sat": ["08:00", "13:00"], "sun": null},
        "order_cut_off_default": "14:00",
        "min_order_cents": 50_000,
        "greeting": "Thank you for calling Mzansi Traders",
        "languages": ["en-ZA", "af-ZA", "zu-ZA"],
        "transfer_number": "+27110000000",
        "closed_dates": ["2026-12-16", "2026-12-25", "2026-12-26", "2027-01-01"]
    });
    sqlx::query("insert into suppliers (id, name, trading_name, vat_number, address, plan, settings) values ($1, 'Mzansi Traders (Pty) Ltd', 'Mzansi Traders', '4000000000', '1 Test Street, Industria, Johannesburg, 2093', 'trial', $2)")
        .bind(s)
        .bind(&settings)
        .execute(&mut *tx)
        .await?;

    // Users: one supplier owner and the founder as platform admin.
    let owner_id = rng.uuid();
    let founder_id = rng.uuid();
    sqlx::query("insert into users (id, email, name) values ($1, 'owner@mzansi.test', 'Test Owner'), ($2, 'founder@voxen.test', 'Voxen Founder')")
        .bind(owner_id)
        .bind(founder_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("insert into memberships (supplier_id, user_id, role) values ($1, $2, 'owner')")
        .bind(s)
        .bind(owner_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("insert into platform_admins (user_id) values ($1) on conflict do nothing")
        .bind(founder_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("insert into phone_numbers (supplier_id, e164, provider, active) values ($1, '+27100000001', 'livekit-test', true) on conflict (e164) do update set supplier_id = excluded.supplier_id")
        .bind(s)
        .execute(&mut *tx)
        .await?;

    // Routes: delivery weekdays, cut-off 14:00 the day before.
    let cut_off = NaiveTime::from_hms_opt(14, 0, 0).unwrap_or_default();
    let route_defs: [(&str, &[Weekday]); 3] = [
        ("Soweto & Joburg South", &[Weekday::Tue, Weekday::Fri]),
        ("East Rand", &[Weekday::Mon, Weekday::Thu]),
        ("Pretoria North", &[Weekday::Wed]),
    ];
    let mut routes: Vec<(Uuid, Vec<RouteDay>)> = Vec::new();
    for (name, days) in route_defs {
        let id = rng.uuid();
        sqlx::query("insert into routes (id, supplier_id, name) values ($1, $2, $3)")
            .bind(id)
            .bind(s)
            .bind(name)
            .execute(&mut *tx)
            .await?;
        let mut rds = Vec::new();
        for wd in days {
            let iso = i16::try_from(wd.number_from_monday()).unwrap_or(1);
            sqlx::query("insert into route_days (supplier_id, route_id, weekday, cut_off_time) values ($1, $2, $3, $4)").bind(s).bind(id).bind(iso).bind(cut_off).execute(&mut *tx).await?;
            rds.push(RouteDay {
                weekday: *wd,
                cut_off,
            });
        }
        routes.push((id, rds));
    }
    summary.routes = routes.len();

    // Price lists: Standard (default) and Trade (about 6% cheaper, extra 3% from 10 units).
    let standard_id = rng.uuid();
    let trade_id = rng.uuid();
    sqlx::query("insert into price_lists (id, supplier_id, name, is_default) values ($1, $3, 'Standard', true), ($2, $3, 'Trade', false)")
        .bind(standard_id)
        .bind(trade_id)
        .bind(s)
        .execute(&mut *tx)
        .await?;
    summary.price_lists = 2;

    // Products: each catalogue variant as sold, then a "case" version, until we have 200.
    let mut products: Vec<ProductRow> = Vec::new();
    let mut singles: Vec<ProductRow> = Vec::new();
    let mut cases: Vec<ProductRow> = Vec::new();
    for (fi, fam) in catalogue.families.iter().enumerate() {
        for (size_key, pack, price) in &fam.variants {
            let size =
                catalogue.sizes.get(size_key).cloned().ok_or_else(|| {
                    anyhow::anyhow!("size {size_key} missing from catalogue sizes")
                })?;
            let spoken = spoken_names(fam, &size, None);
            singles.push(ProductRow {
                id: Uuid::nil(),
                family: fi,
                size_key: size_key.clone(),
                sku: String::new(),
                description: format!("{} {}", fam.name, size_key),
                brand: fam.brand.clone(),
                pack_size: pack.clone(),
                unit: if pack.contains(" x ") { "case" } else { "each" },
                vat: fam.vat,
                standard_price: *price,
                spoken,
            });
            if !pack.contains(" x ") && !matches!(size_key.as_str(), "box" | "pack") {
                cases.push(ProductRow {
                    id: Uuid::nil(),
                    family: fi,
                    size_key: size_key.clone(),
                    sku: String::new(),
                    description: format!("{} {} (case of 6)", fam.name, size_key),
                    brand: fam.brand.clone(),
                    pack_size: format!("6 x {pack}"),
                    unit: "case",
                    vat: fam.vat,
                    standard_price: price * 6 * 97 / 100,
                    spoken: spoken_names(fam, &size, Some(&case_words())),
                });
            }
        }
    }
    products.extend(singles);
    products.extend(cases);
    products.truncate(PRODUCT_COUNT);
    if products.len() < PRODUCT_COUNT {
        anyhow::bail!(
            "catalogue only produced {} products, need {PRODUCT_COUNT}",
            products.len()
        );
    }

    for (i, p) in products.iter_mut().enumerate() {
        p.id = rng.uuid();
        p.sku = format!("MZ{:04}", 1001 + i);
        sqlx::query("insert into products (id, supplier_id, sku, description, brand, pack_size, unit, vat_applicable) values ($1, $2, $3, $4, $5, $6, $7, $8)")
            .bind(p.id)
            .bind(s)
            .bind(&p.sku)
            .bind(&p.description)
            .bind(&p.brand)
            .bind(&p.pack_size)
            .bind(p.unit)
            .bind(p.vat)
            .execute(&mut *tx)
            .await?;
        for (phrase, lang) in &p.spoken {
            let r = sqlx::query("insert into product_spoken_names (supplier_id, product_id, phrase, language, source, approved) values ($1, $2, $3, $4, 'staff', true) on conflict do nothing")
                .bind(s)
                .bind(p.id)
                .bind(phrase)
                .bind(*lang)
                .execute(&mut *tx)
                .await?;
            summary.spoken_names += usize::try_from(r.rows_affected()).unwrap_or(0);
        }
        // A few "learned" names waiting for staff approval, to exercise the editor.
        if i % 25 == 0 {
            sqlx::query("insert into product_spoken_names (supplier_id, product_id, phrase, language, source, approved) values ($1, $2, $3, 'en-ZA', 'learned', false) on conflict do nothing")
                .bind(s)
                .bind(p.id)
                .bind(format!("the {} one", p.brand.to_lowercase()))
                .execute(&mut *tx)
                .await?;
        }

        let trade = p.standard_price * 94 / 100;
        let trade_bulk = trade * 97 / 100;
        sqlx::query("insert into price_list_items (supplier_id, price_list_id, product_id, price_excl_vat_cents, min_qty) values ($1, $2, $3, $4, 1), ($1, $5, $3, $6, 1), ($1, $5, $3, $7, 10)")
            .bind(s)
            .bind(standard_id)
            .bind(p.id)
            .bind(p.standard_price)
            .bind(trade_id)
            .bind(trade)
            .bind(trade_bulk)
            .execute(&mut *tx)
            .await?;

        let on_hand = if rng.chance(6) {
            0
        } else {
            i32::try_from(rng.range(5, 600)).unwrap_or(100)
        };
        sqlx::query("insert into stock_levels (supplier_id, product_id, warehouse, on_hand, reserved, synced_at) values ($1, $2, 'main', $3, 0, $4)")
            .bind(s)
            .bind(p.id)
            .bind(on_hand)
            .bind(now)
            .execute(&mut *tx)
            .await?;
    }
    summary.products = products.len();

    // Substitutes: same size between competing brands.
    let swap_pairs = [
        ("Iwisa Super Maize Meal", "White Star Super Maize Meal"),
        ("Coca-Cola Original", "Coke No Sugar"),
        ("Fanta Orange", "Sprite"),
        ("Joko Tagless Tea Bags", "Five Roses Tea Bags"),
        ("PPC Surebuild Cement 42.5N", "AfriSam All Purpose Cement"),
        (
            "Handy Andy Cream Cleaner Lemon Fresh",
            "Handy Andy Cream Cleaner Ammonia",
        ),
        ("Iron Brew", "Stoney Ginger Beer"),
    ];
    let fam_index: HashMap<&str, usize> = catalogue
        .families
        .iter()
        .enumerate()
        .map(|(i, f)| (f.name.as_str(), i))
        .collect();
    for (a, b) in swap_pairs {
        let (Some(&fa), Some(&fb)) = (fam_index.get(a), fam_index.get(b)) else {
            continue;
        };
        for pa in products.iter().filter(|p| p.family == fa) {
            for pb in products
                .iter()
                .filter(|p| p.family == fb && p.size_key == pa.size_key && p.unit == pa.unit)
            {
                for (x, y) in [(pa.id, pb.id), (pb.id, pa.id)] {
                    let r = sqlx::query("insert into substitutions (supplier_id, product_id, substitute_product_id, rank) values ($1, $2, $3, 1) on conflict do nothing")
                        .bind(s)
                        .bind(x)
                        .bind(y)
                        .execute(&mut *tx)
                        .await?;
                    summary.substitutions += usize::try_from(r.rows_affected()).unwrap_or(0);
                }
            }
        }
    }

    // Specials running this week.
    let special_defs = [
        (
            0usize,
            "percent_off_bp",
            1_000_i64,
            "Coke 2 litres are 10% off this week",
        ),
        (
            40,
            "amount_off_cents",
            500,
            "Iwisa is R5 off a bag this week",
        ),
        (
            70,
            "percent_off_bp",
            1_500,
            "Sunfoil oil is 15% off until next Friday",
        ),
        (120, "percent_off_bp", 500, "Handy Andy is 5% off this week"),
        (150, "amount_off_cents", 1_000, "Joko tea is R10 off a box"),
    ];
    for (idx, kind, value, pitch) in special_defs {
        let Some(p) = products.get(idx) else { continue };
        sqlx::query("insert into specials (supplier_id, product_id, discount_type, value, starts_at, ends_at, pitch_text) values ($1, $2, $3, $4, $5, $6, $7)")
            .bind(s)
            .bind(p.id)
            .bind(kind)
            .bind(value)
            .bind(now - Duration::days(3))
            .bind(now + Duration::days(11))
            .bind(pitch)
            .execute(&mut *tx)
            .await?;
        summary.specials += 1;
    }
    for (kind, cfg) in [
        (
            "usual",
            serde_json::json!({"lookback_orders": 6, "min_share": 0.5}),
        ),
        (
            "frequently_bought_with",
            serde_json::json!({"min_support": 0.2}),
        ),
        ("special", serde_json::json!({"max_per_call": 1})),
    ] {
        sqlx::query("insert into suggestion_rules (supplier_id, type, config) values ($1, $2, $3)")
            .bind(s)
            .bind(kind)
            .bind(cfg)
            .execute(&mut *tx)
            .await?;
    }

    // Customers.
    let owners = [
        "Thabo",
        "Lerato",
        "Sipho",
        "Naledi",
        "Bongani",
        "Zanele",
        "Pieter",
        "Annelie",
        "Mandla",
        "Nomsa",
        "Kagiso",
        "Ayanda",
        "Johan",
        "Precious",
        "Themba",
        "Fatima",
        "Ravi",
        "Busi",
        "Sello",
        "Marietjie",
        "Lungi",
        "Tshepo",
        "Mpho",
        "Gift",
        "Karabo",
    ];
    let kinds = [
        ("Spaza", "spaza"),
        ("Tuckshop", "spaza"),
        ("Superette", "spaza"),
        ("Hardware", "contractor"),
        ("Builders", "contractor"),
        ("Hair Salon", "salon"),
        ("Beauty Studio", "salon"),
        ("Kitchen", "restaurant"),
        ("Shisanyama", "restaurant"),
        ("Takeaways", "restaurant"),
    ];
    let areas = [
        "Soweto",
        "Tembisa",
        "Alexandra",
        "Germiston",
        "Benoni",
        "Soshanguve",
        "Mamelodi",
        "Boksburg",
        "Diepsloot",
        "Akasia",
    ];
    let mut customers: Vec<(Uuid, usize, Uuid, Vec<Uuid>)> = Vec::new(); // (id, route idx, price list, usual basket)
    for c in 0..CUSTOMER_COUNT {
        let id = rng.uuid();
        let owner = owners[c % owners.len()];
        let (kind, segment) = kinds[(c * 7 + c / 3) % kinds.len()];
        let area = *rng.pick(&areas);
        let name = format!("{owner}'s {kind} {area}");
        let route_idx = c % routes.len();
        let price_list = if rng.chance(40) {
            trade_id
        } else {
            standard_id
        };
        let cod = rng.chance(20);
        let limit = if cod { 0 } else { rng.range(5, 60) * 100_000 };
        let balance = if cod {
            0
        } else {
            limit * rng.range(0, 90) / 100
        };
        let overdue = if !cod && rng.chance(10) {
            balance / 3
        } else {
            0
        };
        let vat_no = if rng.chance(30) {
            Some(format!("4{:09}", rng.range(0, 999_999_999)))
        } else {
            None
        };
        let address = format!("{} {} Street, {area}", rng.range(1, 999), owner);
        sqlx::query("insert into customer_accounts (id, supplier_id, account_code, business_name, vat_number, billing_address, delivery_address, route_id, price_list_id, credit_limit_cents, balance_cents, overdue_cents, terms, payment_type) values ($1, $2, $3, $4, $5, $6, $6, $7, $8, $9, $10, $11, $12, $13)")
            .bind(id)
            .bind(s)
            .bind(format!("{}{:03}", segment[..3].to_uppercase(), c + 1))
            .bind(&name)
            .bind(vat_no)
            .bind(&address)
            .bind(routes[route_idx].0)
            .bind(price_list)
            .bind(limit)
            .bind(balance)
            .bind(overdue)
            .bind(if cod { "COD" } else { "30 days" })
            .bind(if cod { "cod" } else { "account" })
            .execute(&mut *tx)
            .await?;

        let lang = match rng.below(10) {
            0..=4 => "en-ZA",
            5..=7 => "zu-ZA",
            _ => "af-ZA",
        };
        let contact_count = if rng.chance(30) { 2 } else { 1 };
        for k in 0..contact_count {
            let phone = format!("+2771000{:04}", c * 2 + k);
            sqlx::query("insert into customer_contacts (supplier_id, customer_account_id, name, phone_e164, whatsapp_opt_in, can_order, can_hear_balance, preferred_language) values ($1, $2, $3, $4, $5, true, $6, $7)")
                .bind(s)
                .bind(id)
                .bind(if k == 0 { owner.to_string() } else { format!("{owner}'s assistant") })
                .bind(phone)
                .bind(rng.chance(85))
                .bind(k == 0)
                .bind(lang)
                .execute(&mut *tx)
                .await?;
            summary.contacts += 1;
        }

        // Usual basket: 4 to 10 products, biased to the customer's segment.
        let basket_size = usize::try_from(rng.range(4, 10)).unwrap_or(5);
        let mut basket: Vec<Uuid> = Vec::new();
        while basket.len() < basket_size {
            let p = rng.pick(&products);
            let fits = segment_fits(segment, &catalogue.families[p.family].name);
            if (fits || rng.chance(10)) && !basket.contains(&p.id) {
                basket.push(p.id);
            }
        }
        customers.push((id, route_idx, price_list, basket));
    }
    summary.customers = customers.len();

    // Six months of order history.
    let tiers: HashMap<(Uuid, Uuid), Vec<PriceTier>> = products
        .iter()
        .flat_map(|p| {
            let trade = p.standard_price * 94 / 100;
            [
                (
                    (standard_id, p.id),
                    vec![PriceTier {
                        min_qty: 1,
                        price_excl_vat_cents: p.standard_price,
                    }],
                ),
                (
                    (trade_id, p.id),
                    vec![
                        PriceTier {
                            min_qty: 1,
                            price_excl_vat_cents: trade,
                        },
                        PriceTier {
                            min_qty: 10,
                            price_excl_vat_cents: trade * 97 / 100,
                        },
                    ],
                ),
            ]
        })
        .collect();
    let vat_of: HashMap<Uuid, bool> = products.iter().map(|p| (p.id, p.vat)).collect();
    let all_ids: Vec<Uuid> = products.iter().map(|p| p.id).collect();
    let start = now - Duration::days(HISTORY_DAYS);

    for (cust_id, route_idx, price_list, basket) in &customers {
        let mut t = start + Duration::hours(rng.range(0, 24 * 10));
        let every_days = rng.range(5, 14);
        while t < now - Duration::days(1) {
            let mut lines: Vec<(Uuid, i32)> = Vec::new();
            for pid in basket {
                if rng.chance(80) {
                    lines.push((*pid, i32::try_from(rng.range(1, 24)).unwrap_or(1)));
                }
            }
            for _ in 0..rng.range(0, 2) {
                let pid = *rng.pick(&all_ids);
                if !lines.iter().any(|(p, _)| *p == pid) {
                    lines.push((pid, i32::try_from(rng.range(1, 6)).unwrap_or(1)));
                }
            }
            if lines.is_empty() {
                t += Duration::days(every_days);
                continue;
            }

            let mut priced = Vec::with_capacity(lines.len());
            for (pid, qty) in &lines {
                let tier = tiers
                    .get(&(*price_list, *pid))
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let unit = unit_price_excl_vat(tier, *qty, None)?;
                let rate = if vat_of.get(pid).copied().unwrap_or(true) {
                    VAT_BP
                } else {
                    0
                };
                priced.push(LineInput {
                    qty: *qty,
                    unit_price_excl_vat_cents: unit,
                    vat_rate_bp: u32::try_from(rate).unwrap_or(0),
                });
            }
            let totals = compute_totals(&priced)?;
            let local = sast.from_utc_datetime(&t.naive_utc()).naive_local();
            let delivery = next_delivery_date(&routes[*route_idx].1, local, &[]).ok();

            let order_id = rng.uuid();
            sqlx::query("insert into orders (id, supplier_id, customer_account_id, status, delivery_date, delivery_type, subtotal_cents, vat_cents, total_cents, verified_caller, created_at, updated_at) values ($1, $2, $3, 'dispatched', $4, 'delivery', $5, $6, $7, true, $8, $8)")
                .bind(order_id)
                .bind(s)
                .bind(cust_id)
                .bind(delivery)
                .bind(totals.subtotal_excl_vat_cents)
                .bind(totals.vat_cents)
                .bind(totals.total_incl_vat_cents)
                .bind(t)
                .execute(&mut *tx)
                .await?;
            for (((pid, qty), input), lt) in lines.iter().zip(&priced).zip(&totals.lines) {
                sqlx::query("insert into order_lines (supplier_id, order_id, product_id, qty, unit_price_excl_vat_cents, vat_rate_bp, line_total_cents, source, created_at, updated_at) values ($1, $2, $3, $4, $5, $6, $7, 'spoken', $8, $8)")
                    .bind(s)
                    .bind(order_id)
                    .bind(pid)
                    .bind(qty)
                    .bind(input.unit_price_excl_vat_cents)
                    .bind(i32::try_from(input.vat_rate_bp).unwrap_or(0))
                    .bind(lt.line_total_excl_vat_cents)
                    .bind(t)
                    .execute(&mut *tx)
                    .await?;
                summary.order_lines += 1;
            }
            summary.orders += 1;
            t += Duration::days(every_days) + Duration::hours(rng.range(-30, 30));
        }
    }

    tx.commit().await?;
    Ok(summary)
}

fn case_words() -> Phrases {
    Phrases {
        en: "case of".into(),
        af: "kis".into(),
        zu: "ibhokisi le".into(),
    }
}

/// Spoken names for one product: each family phrase combined with the size phrase,
/// plus the bare brand phrase, in all three languages.
fn spoken_names(
    fam: &Family,
    size: &Phrases,
    case: Option<&Phrases>,
) -> Vec<(String, &'static str)> {
    let mut out = Vec::new();
    for (list, size_phrase, case_word, lang) in [
        (
            &fam.spoken.en,
            &size.en,
            case.map(|c| c.en.as_str()),
            "en-ZA",
        ),
        (
            &fam.spoken.af,
            &size.af,
            case.map(|c| c.af.as_str()),
            "af-ZA",
        ),
        (
            &fam.spoken.zu,
            &size.zu,
            case.map(|c| c.zu.as_str()),
            "zu-ZA",
        ),
    ] {
        for phrase in list.iter().take(2) {
            let base = format!("{phrase} {size_phrase}");
            out.push((
                case_word.map_or_else(|| base.clone(), |w| format!("{w} {base}")),
                lang,
            ));
        }
    }
    out
}

fn segment_fits(segment: &str, family_name: &str) -> bool {
    let n = family_name.to_lowercase();
    let building = ["cement", "sand", "dulux"].iter().any(|w| n.contains(w));
    let beauty = ["hair", "relaxer", "vaseline", "soap", "toothpaste"]
        .iter()
        .any(|w| n.contains(w));
    match segment {
        "contractor" => building || n.contains("coca") || n.contains("water"),
        "salon" => beauty || n.contains("tea") || n.contains("twinsaver") || n.contains("handy"),
        "restaurant" => !building && !beauty,
        _ => !building,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rng_is_deterministic_and_makes_v4_uuids() {
        let mut a = Rng(1);
        let mut b = Rng(1);
        assert_eq!(a.next(), b.next());
        let id = a.uuid();
        assert_eq!(id.get_version_num(), 4);
        assert_eq!(a.range(3, 3), 3);
    }

    #[test]
    fn catalogue_parses_and_has_enough_products() {
        let raw = include_str!("../../../../../seed/catalogue.json");
        let c: Catalogue = serde_json::from_str(raw).unwrap();
        for f in &c.families {
            for (size, _, price) in &f.variants {
                assert!(c.sizes.contains_key(size), "missing size {size}");
                assert!(*price > 0);
            }
        }
        assert!(c.families.iter().map(|f| f.variants.len()).sum::<usize>() >= PRODUCT_COUNT / 2);
    }

    #[test]
    fn spoken_names_cover_three_languages() {
        let fam = Family {
            brand: "Coca-Cola".into(),
            name: "Coke".into(),
            vat: true,
            spoken: SpokenLists {
                en: vec!["coke".into()],
                af: vec!["coke".into()],
                zu: vec!["ikhoki".into()],
            },
            variants: vec![],
        };
        let size = Phrases {
            en: "two litre".into(),
            af: "twee liter".into(),
            zu: "amalitha amabili".into(),
        };
        let names = spoken_names(&fam, &size, None);
        assert!(names.contains(&("coke two litre".into(), "en-ZA")));
        assert!(names.contains(&("ikhoki amalitha amabili".into(), "zu-ZA")));
        let cased = spoken_names(&fam, &size, Some(&case_words()));
        assert!(cased.contains(&("kis coke twee liter".into(), "af-ZA")));
    }
}
