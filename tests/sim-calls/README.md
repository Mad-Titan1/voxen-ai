# Simulated callers

Each `*.yaml` file here is one pretend phone call. `make sim` plays every call
through the real agent tools against the real API on a fresh copy of the test
data, then prints a report:

- **pass rate** (target 95% or more),
- **wrong prices or totals** (must be 0): every price and total the API returns is
  checked against a separate calculator written in Python (`voice_agent/sim/oracle.py`),
- **latency** of each agent turn and API call (text only; speech and LLM time are not included).

`make sim` exits with an error if any price is wrong, any API call fails, or the
pass rate is below 95%. CI runs it on every push.

## Commands

```bash
make sim                                  # run all calls
./scripts/sim.sh --only credit-hold       # one category
./scripts/sim.sh --only changes-004 --verbose   # one call, show what was said
make sim-generate                         # rewrite the YAML files from the seed data
```

## Format

```yaml
id: changes-001
category: changes
caller: '+27710000098'      # null = withheld number
account_code: RES002        # optional: said when the number isn't on file
language: en-ZA
steps:
- say: case of handy andy seven fifty   # what the caller says
  qty: 5
  want: MZ1174                           # the product they mean
  alt_say: M Z one one seven four        # optional: said if the agent didn't get it
  accept_substitute: true                # optional: when out of stock
- change_line: 3                         # or remove_line: 2, usual: true, ask_price: ... + want: ...
  qty: 1
end: submit                              # or hang_up
expect:
  outcome: awaiting_confirmation         # on_hold, handoff, no_order
  hold_reason: credit                    # optional: overdue, credit, unverified
  handoff_reason: misunderstood          # optional: large_order, ...
  lines:
  - sku: MZ1174
    qty: 5
```

The simulated agent follows the prompt's rules: use a confident match, otherwise
ask "did you mean" and let the caller pick; hand off when a tool says to; read the
order back before submitting. Expectations come from the written business rules,
never from running the API.

## Categories

| Category | What it covers |
|---|---|
| spoken-names, stt-digits | slang names, and how speech-to-text writes them ("coke 2l") |
| product-codes | codes read off a stock sheet ("M Z one double oh five") |
| afrikaans, isizulu, mixed-language | names in other languages, and mixes in one call |
| changes | change a quantity or take a line off |
| out-of-stock | not enough stock: take the substitute, or carry on |
| credit-hold, cash-on-delivery | overdue and over-limit holds; COD never held |
| unknown-caller | number not on file, with and without an account code |
| usual-order | "same as last time" |
| misunderstood | two misunderstandings: hand off to a person |
| large-order | over R50 000: hand off for a quote |
| price-check | the price the caller hears matches the price list |

Hand-written calls are welcome: add a YAML file in a new folder (for example
`tests/sim-calls/manual/`) so `make sim-generate` doesn't overwrite it. Only the
generated category folders are rewritten.
