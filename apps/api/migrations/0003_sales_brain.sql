-- Phase 3: phonetic product matching, A/B variants, hand-off tasks.

-- Double Metaphone of every word, joined. Catches sound-alike speech-to-text
-- errors ("eye wiser" ~ "iwisa", "handy andi" ~ "handy andy").
create or replace function voxen_phonetic(t text) returns text
language sql immutable parallel safe as $$
  select coalesce(string_agg(nullif(dmetaphone(w), ''), ' ' order by ord), '')
  from regexp_split_to_table(lower(coalesce(t, '')), '[^a-z0-9]+') with ordinality as x(w, ord)
  where w <> ''
$$;

alter table product_spoken_names add column phonetic text generated always as (voxen_phonetic(phrase)) stored;
create index spoken_names_phonetic_trgm on product_spoken_names using gin (phonetic gin_trgm_ops);
alter table products add column phonetic text generated always as (voxen_phonetic(description)) stored;

-- Which LLM/voice variant handled the call (A/B tests).
alter table calls add column variant text;

-- A hand-off records why, so the dashboard can sort callbacks.
alter table tasks add column reason text;
