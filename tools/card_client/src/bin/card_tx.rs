//! Prints unsigned card transactions. It signs nothing, sends nothing and makes no
//! network calls: every piece of chain data it needs is passed in.
//!
//! Usage (amounts in lamports, `CONFIG` = base64 of the config account's data,
//! `BLOCKHASH` = a recent blockhash in base58):
//!
//!   card_tx addresses NUMBER [HOLDER]
//!   card_tx read-config CONFIG
//!   card_tx read-card CARD_DATA_BASE64
//!   card_tx ask CONFIG NUMBER LEG
//!   card_tx create HOLDER CONFIG LAMPORTS BLOCKHASH
//!   card_tx top-up HOLDER NUMBER LAMPORTS BLOCKHASH
//!   card_tx deposit-sharp HOLDER CONFIG NUMBER AMOUNT BLOCKHASH [--from TOKEN_ACCOUNT]
//!   card_tx swap HOLDER CONFIG NUMBER LEG AMOUNT_IN MIN_OUT JUPITER_JSON_FILE BLOCKHASH
//!   card_tx read-order ORDER_DATA_BASE64
//!   card_tx place-order HOLDER CONFIG NUMBER BUYER WAIT0 .. WAIT5 MIN0 .. MIN5 EXPIRES_AT FEE_PER_LEG BLOCKHASH [--create LAMPORTS | --top-up LAMPORTS]
//!   card_tx fill BUYER CONFIG CARD_DATA_BASE64 ORDER_DATA_BASE64 LEG MIN_FEE JUPITER_JSON_FILE BLOCKHASH
//!   card_tx tidy BUYER HOLDER NUMBER MINT TOKEN_PROGRAM BLOCKHASH
//!   card_tx close-order SIGNER HOLDER NUMBER BLOCKHASH
//!   card_tx ask-sell CONFIG NUMBER LEG
//!   card_tx read-sell-order SELL_ORDER_DATA_BASE64
//!   card_tx place-sell-order HOLDER CONFIG NUMBER BUYER TOKENS0 .. TOKENS5 MIN_SOL0 .. MIN_SOL5 HELD0 .. HELD5 EXPIRES_AT FEE_PER_LEG BLOCKHASH [--replace]
//!   card_tx sell BUYER CONFIG CARD_DATA_BASE64 SELL_ORDER_DATA_BASE64 LEG MIN_FEE JUPITER_JSON_FILE BLOCKHASH [--held N]
//!   card_tx tidy-sell BUYER HOLDER NUMBER MINT TOKEN_PROGRAM BLOCKHASH
//!   card_tx close-sell-order SIGNER HOLDER NUMBER BLOCKHASH
//!   card_tx withdraw HOLDER CONFIG NUMBER BPS SKIP_MASK BLOCKHASH [--make-accounts]
//!   card_tx close HOLDER CONFIG NUMBER BLOCKHASH [--make-accounts] [--no-burn]
//!   card_tx transfer HOLDER RECIPIENT CONFIG NUMBER MIN0 MIN1 MIN2 MIN3 MIN4 MIN5 MIN_PENDING BLOCKHASH [--pay LAMPORTS]
//!
//! `withdraw` with BPS 10000 and SKIP_MASK 0 always closes the card in the same
//! transaction. `transfer` is signed by both sides; the recipient pays the fee, and
//! with `--pay` the recipient's payment to the holder rides in front of the transfer.
//! The transfer is always the last instruction; the program refuses it anywhere else.
//!
//! `deposit-sharp` moves AMOUNT of the holder's own SHARP (smallest units, 6 decimals)
//! into the card. It makes the card's SHARP account first if it is missing. `--from`
//! names another SHARP token account the holder owns instead of the usual one.
//!
//! `swap` refuses unless a second quote agrees with the one inside the route. The
//! second quote is the `second_quote` entry scripts/jupiter_route.py writes into the
//! answer file, or the file named with `--second-quote`.
//!
//! `place-order` lets BUYER do the six buys, for at least MIN0 to MIN5 raw tokens, until
//! EXPIRES_AT (unix time, at most a day away). WAIT0 to WAIT5 are the lamports waiting per
//! leg once the pay-in is in; if the card then holds anything else it fails. With `--create` or `--top-up` the pay-in
//! rides in front of it, so the holder signs once for everything. `fill` is the buyer's
//! side: it takes the amount and the minimum from the order, refuses an order that names
//! another buyer, pays less than MIN_FEE lamports for the leg or has nothing left on it, and holds the route to the same quote checks
//! as `swap`. The minimum it checks is the higher of the order's and the route's own.
//!
//! `place-sell-order` lets BUYER sell up to TOKENS0 to TOKENS5 raw tokens of each leg (0
//! leaves a leg alone), each for at least MIN_SOL lamports, until EXPIRES_AT. HELD0 to
//! HELD5 are the balances the holder read: the card must hold at least that much when the
//! order is placed. `--replace` closes the holder's open sell order in front of it. `sell` is
//! the buyer's side and works like `fill`; the SOL goes to the holder's wallet. The amount is
//! the order's, or all the card holds if that is less. What it holds is read from CARD_DATA,
//! a copy that can be out of date: `--held` gives the leg account's real balance instead.
//! JUPITER_JSON_FILE is an answer for the accounts `ask-sell` prints, with a `second_quote`
//! for the same sale (scripts/jupiter_route.py asks for purchases only).
//!
//! `withdraw`, `close` and `transfer` need the account data of every Token-2022 mint
//! they touch (`--mint`), to see a transfer hook or a pause. A mint with a hook also
//! needs the hook's account list (`--hook-list`).
//!
//! Options:
//!   --table ADDRESS=BASE64      a lookup table and its account data (repeatable)
//!   --units N                   compute unit limit (default 400000; 800000 for withdraw and close, 1000000 for swap, fill and sell)
//!   --price N                   micro-lamports per compute unit (default 0)
//!   --mint ADDRESS=BASE64       a leg's mint account data (repeatable)
//!   --hook-list MINT=BASE64     the data of that mint's hook list account (repeatable)
//!   --no-mint-check             build without the mint data (no hook, no pause check)
//!   --from ADDRESS              deposit-sharp: the holder's SHARP token account to take from
//!   --held N                    sell: the leg account's real balance, in raw tokens
//!   --replace                   place-sell-order: close the holder's open sell order first
//!   --second-quote FILE         a quote from another source: inputMint, outputMint, inAmount, outAmount
//!   --tolerance-bps N           how far apart the two quotes may be (default 100)
//!   --max-slippage-bps N        how far under the lower quote MIN_OUT may be (default 300)
//!   --allow-unknown-pools       pass on a route through a pool type this tool cannot read to the
//!                               byte; the check that nothing follows the fee byte is then not made

use {
    anchor_lang::solana_program::{
        instruction::{AccountMeta, Instruction},
        pubkey::Pubkey,
    },
    base64::Engine,
    card_client::*,
};

fn die(msg: impl AsRef<str>) -> ! {
    eprintln!("card_tx: {}", msg.as_ref());
    std::process::exit(1)
}
fn key(s: &str) -> Pubkey {
    s.parse().unwrap_or_else(|_| die(format!("not an address: {s}")))
}
fn num<T: std::str::FromStr>(s: &str) -> T {
    s.parse().unwrap_or_else(|_| die(format!("not a number: {s}")))
}
fn b64(s: &str) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD.decode(s.trim()).unwrap_or_else(|_| die("bad base64"))
}
fn cfg(s: &str) -> ConfigView {
    decode_config(&b64(s)).unwrap_or_else(|e| die(e))
}
fn blockhash(s: &str) -> [u8; 32] {
    s.parse::<solana_hash::Hash>().unwrap_or_else(|_| die("bad blockhash")).to_bytes()
}

struct Opts {
    tables: Vec<(Pubkey, Vec<Pubkey>)>,
    units: u32,
    price: u64,
    make_accounts: bool,
    burn: bool,
    pay: u64,
    create: Option<u64>,
    top_up: Option<u64>,
    held: Option<u64>,
    replace: bool,
    mints: Vec<(Pubkey, Vec<u8>)>,
    hook_lists: Vec<(Pubkey, Vec<u8>)>,
    mint_check: bool,
    second_quote: Option<String>,
    from: Option<String>,
    limits: QuoteLimits,
    unknown_pools: bool,
}

/// What the mint data passed in says about leg `i`'s token. Dies if a Token-2022
/// leg's mint data was not passed and the check was not waived.
fn leg_facts(o: &Opts, legs: &Legs, i: usize) -> MintFacts {
    let none = MintFacts { paused: false, hook_program: None };
    if legs.programs[i] != TOKEN_2022 {
        return none;
    }
    match o.mints.iter().find(|(k, _)| *k == legs.mints[i]) {
        Some((_, d)) => mint_facts(&TOKEN_2022, d).unwrap_or_else(|e| die(format!("leg {i}: {e}"))),
        None if o.mint_check => die(format!(
            "leg {i}: pass the mint account's data with --mint {}=BASE64 (it tells whether the token has a transfer hook or is paused), or --no-mint-check",
            legs.mints[i]
        )),
        None => none,
    }
}

/// The transfer hook accounts a withdrawal of the legs not in `skip` needs.
fn hook_accounts(o: &Opts, legs: &Legs, holder: &Pubkey, n: u64, skip: u8) -> Vec<AccountMeta> {
    let c = card(n);
    let mut out = vec![];
    for i in 0..legs.mints.len() {
        if skip & (1 << i) != 0 {
            continue;
        }
        let f = leg_facts(o, legs, i);
        if f.paused {
            eprintln!("card_tx: note: leg {i}'s token is paused by its issuer; if the card holds any, the transaction fails. Leave it in the card with bit {i} of SKIP_MASK");
        }
        if let Some(hook) = f.hook_program {
            let (mint, program) = (legs.mints[i], legs.programs[i]);
            let list = o.hook_lists.iter().find(|(k, _)| *k == mint).map(|(_, d)| d).unwrap_or_else(|| {
                die(format!("leg {i} has a transfer hook; pass the data of account {} with --hook-list {mint}=BASE64", hook_list_address(&mint, &hook)))
            });
            out.extend(hook_metas(&mint, &hook, list, &ata(&c, &mint, &program), &ata(holder, &mint, &program), &c).unwrap_or_else(|e| die(format!("leg {i}: {e}"))));
        }
    }
    out
}

/// Reads the Jupiter answer in `path` and holds it to the quote checks, for a purchase or
/// (`selling`) a sale. `min_out` gives the least the swap will accept.
#[allow(clippy::too_many_arguments)]
fn checked_route(o: &Opts, path: &str, n: u64, leg: usize, legs: &Legs, selling: bool, amount_in: u64, min_out: impl Fn(&Route) -> u64) -> Route {
    let json = std::fs::read_to_string(path).unwrap_or_else(|e| die(format!("cannot read {path}: {e}")));
    let read = if selling { sell_route_from_jupiter_with } else { route_from_jupiter_with };
    let route = read(&json, n, leg, legs, o.unknown_pools).unwrap_or_else(|e| die(e));
    // The minimum must not rest on the answer being executed alone.
    let second: serde_json::Value = match &o.second_quote {
        Some(f) => serde_json::from_str(&std::fs::read_to_string(f).unwrap_or_else(|e| die(format!("cannot read {f}: {e}")))).unwrap_or_else(|_| die("the second quote is not JSON")),
        None => serde_json::from_str::<serde_json::Value>(&json).ok().and_then(|v| v.get("second_quote").cloned()).unwrap_or_else(|| {
            die("no second quote: the answer file has no second_quote entry (scripts/jupiter_route.py writes one for a purchase) and --second-quote was not given")
        }),
    };
    let second = quote_from_json(&second).unwrap_or_else(|e| die(e));
    let check = if selling { check_sell_quotes } else { check_quotes };
    check(&route, &second, leg, legs, amount_in, min_out(&route), &o.limits).unwrap_or_else(|e| die(e));
    for t in &route.lookup_tables {
        if !o.tables.iter().any(|(k, _)| k == t) {
            eprintln!("card_tx: note: the route uses lookup table {t}; pass it with --table or the transaction may not fit");
        }
    }
    route
}

fn emit(holder: &Pubkey, ixs: Vec<Instruction>, bh: &str, o: &Opts) {
    emit_for(holder, &[], ixs, bh, o)
}

/// `payer` signs first and pays the fee; `others` sign after it.
fn emit_for(payer: &Pubkey, others: &[Pubkey], ixs: Vec<Instruction>, bh: &str, o: &Opts) {
    let mut all = budget_ixs(o.units, o.price);
    all.extend(ixs);
    let tx = unsigned_tx_for(payer, others, &all, blockhash(bh), &o.tables).unwrap_or_else(|e| die(e));
    if !tx.fits() {
        die(format!("the transaction is {} bytes, over the {MAX_TX_BYTES} byte limit; pass a lookup table with --table", tx.bytes.len()));
    }
    let mut signers = vec![payer.to_string()];
    signers.extend(others.iter().map(|k| k.to_string()));
    println!("{}", serde_json::json!({"transaction": tx.base64(), "bytes": tx.bytes.len(), "accounts": tx.accounts, "signers": signers}));
}

fn main() {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let mut o = Opts {
        tables: vec![],
        units: 400_000,
        price: 0,
        make_accounts: false,
        burn: true,
        pay: 0,
        create: None,
        top_up: None,
        held: None,
        replace: false,
        mints: vec![],
        hook_lists: vec![],
        mint_check: true,
        second_quote: None,
        from: None,
        limits: QuoteLimits::default(),
        unknown_pools: false,
    };
    let mut a: Vec<String> = vec![];
    let mut units_given = false;
    let mut it = raw.into_iter();
    while let Some(x) = it.next() {
        match x.as_str() {
            "--table" => {
                let v = it.next().unwrap_or_else(|| die("--table needs ADDRESS=BASE64"));
                let (k, d) = v.split_once('=').unwrap_or_else(|| die("--table needs ADDRESS=BASE64"));
                o.tables.push((key(k), lookup_table_addresses(&b64(d))));
            }
            "--units" => {
                o.units = num(&it.next().unwrap_or_else(|| die("--units needs a number")));
                units_given = true;
            }
            "--price" => o.price = num(&it.next().unwrap_or_else(|| die("--price needs a number"))),
            "--make-accounts" => o.make_accounts = true,
            "--no-burn" => o.burn = false,
            "--no-mint-check" => o.mint_check = false,
            "--allow-unknown-pools" => o.unknown_pools = true,
            "--pay" => o.pay = num(&it.next().unwrap_or_else(|| die("--pay needs a number"))),
            "--create" => o.create = Some(num(&it.next().unwrap_or_else(|| die("--create needs a number of lamports")))),
            "--top-up" => o.top_up = Some(num(&it.next().unwrap_or_else(|| die("--top-up needs a number of lamports")))),
            "--held" => o.held = Some(num(&it.next().unwrap_or_else(|| die("--held needs a number of raw tokens")))),
            "--replace" => o.replace = true,
            "--mint" | "--hook-list" => {
                let v = it.next().unwrap_or_else(|| die(format!("{x} needs ADDRESS=BASE64")));
                let (k, d) = v.split_once('=').unwrap_or_else(|| die(format!("{x} needs ADDRESS=BASE64")));
                if x == "--mint" { &mut o.mints } else { &mut o.hook_lists }.push((key(k), b64(d)));
            }
            "--from" => o.from = Some(it.next().unwrap_or_else(|| die("--from needs a token account address"))),
            "--second-quote" => o.second_quote = Some(it.next().unwrap_or_else(|| die("--second-quote needs a file"))),
            "--tolerance-bps" => o.limits.tolerance_bps = num(&it.next().unwrap_or_else(|| die("--tolerance-bps needs a number"))),
            "--max-slippage-bps" => o.limits.max_slippage_bps = num(&it.next().unwrap_or_else(|| die("--max-slippage-bps needs a number"))),
            s if s.starts_with("--") => die(format!("unknown option {s}")),
            _ => a.push(x),
        }
    }
    let need = |n: usize| {
        if a.len() != n + 1 {
            die("wrong number of arguments; see the top of tools/card_client/src/bin/card_tx.rs")
        }
    };
    match a.first().map(String::as_str) {
        Some("addresses") => {
            if a.len() < 2 {
                die("addresses NUMBER [HOLDER]")
            }
            let n: u64 = num(&a[1]);
            let mut v = serde_json::json!({
                "program": PROGRAM_ID.to_string(), "config": config().to_string(), "collection_mint": collection_mint().to_string(),
                "card": card(n).to_string(), "nft_mint": nft_mint(n).to_string(), "metadata": metadata(&nft_mint(n)).to_string(),
                "display": display_number(n),
            });
            if let Some(h) = a.get(2) {
                v["nft_token"] = nft_token(&key(h), n).to_string().into();
                v["order"] = order(n, &key(h)).to_string().into();
                v["sell_order"] = sell_order(n, &key(h)).to_string().into();
            }
            println!("{v}");
        }
        Some("read-config") => {
            need(1);
            let c = cfg(&a[1]);
            println!(
                "{}",
                serde_json::json!({
                    "mints": c.legs.mints.iter().map(|k| k.to_string()).collect::<Vec<_>>(),
                    "token_programs": c.legs.programs.iter().map(|k| k.to_string()).collect::<Vec<_>>(),
                    "collection_mint": c.collection_mint.to_string(), "next_number": c.next_number, "open_cards": c.open_cards,
                    "base_uri": c.base_uri,
                })
            );
        }
        Some("read-card") => {
            need(1);
            let c = decode_card(&b64(&a[1])).unwrap_or_else(|e| die(e));
            println!(
                "{}",
                serde_json::json!({
                    "number": c.number, "display": display_number(c.number), "nft_mint": c.nft_mint.to_string(), "amounts": c.amounts,
                    "pending_lamports": c.pending, "spent_lamports": c.spent, "paid_in_lamports": c.paid_in,
                    "refunded_lamports": c.refunded, "created_at": c.created_at,
                })
            );
        }
        Some(cmd @ ("ask" | "ask-sell")) => {
            need(3);
            let (n, leg, legs): (u64, usize, Legs) = (num(&a[2]), num(&a[3]), cfg(&a[1]).legs);
            if leg >= legs.mints.len() {
                die("LEG is 0 to 5")
            }
            let q = if cmd == "ask" { jupiter_ask(n, leg, &legs) } else { jupiter_ask_sell(n, leg, &legs) };
            println!(
                "{}",
                serde_json::json!({
                    "inputMint": q.input_mint.to_string(), "outputMint": q.output_mint.to_string(),
                    "userPublicKey": q.user_public_key.to_string(), "destinationTokenAccount": q.destination_token_account.to_string(),
                    "wrapAndUnwrapSol": false,
                })
            );
        }
        Some("create") => {
            need(4);
            let h = key(&a[1]);
            emit(&h, vec![create_card_ix(&h, cfg(&a[2]).next_number, num(&a[3]))], &a[4], &o);
        }
        Some("top-up") => {
            need(4);
            let h = key(&a[1]);
            emit(&h, vec![top_up_ix(&h, num(&a[2]), num(&a[3]))], &a[4], &o);
        }
        Some("deposit-sharp") => {
            need(5);
            let (h, legs, n, amount): (Pubkey, Legs, u64, u64) = (key(&a[1]), cfg(&a[2]).legs, num(&a[3]), num(&a[4]));
            if amount == 0 {
                die("AMOUNT must be over zero")
            }
            if legs.programs[sharp_card::SHARP_LEG] != TOKEN {
                die("the config's SHARP leg is not a plain SPL token")
            }
            let mut ixs = deposit_sharp_ixs(&h, n, &legs, amount);
            if let Some(from) = &o.from {
                ixs[1] = deposit_sharp_ix_from(&h, &key(from), n, &legs, amount);
            }
            emit(&h, ixs, &a[5], &o);
        }
        Some("swap") => {
            need(8);
            let (h, legs, n, leg): (Pubkey, Legs, u64, usize) = (key(&a[1]), cfg(&a[2]).legs, num(&a[3]), num(&a[4]));
            if leg >= legs.mints.len() {
                die("LEG is 0 to 5")
            }
            let (amount_in, min_out): (u64, u64) = (num(&a[5]), num(&a[6]));
            let route = checked_route(&o, &a[7], n, leg, &legs, false, amount_in, |_| min_out);
            if !units_given {
                o.units = 1_000_000;
            }
            emit(&h, swap_leg_ixs(&h, n, leg, &legs, amount_in, min_out, &JUPITER, &route), &a[8], &o);
        }
        Some("read-order") => {
            need(1);
            let r = decode_order(&b64(&a[1])).unwrap_or_else(|e| die(e));
            println!(
                "{}",
                serde_json::json!({
                    "card": r.card.to_string(), "holder": r.holder.to_string(), "buyer": r.buyer.to_string(), "lamports": r.lamports,
                    "min_out": r.min_out, "expires_at": r.expires_at, "fee_per_leg": r.fee_per_leg,
                })
            );
        }
        Some("place-order") => {
            need(19);
            let (h, c, n, buyer): (Pubkey, ConfigView, u64, Pubkey) = (key(&a[1]), cfg(&a[2]), num(&a[3]), key(&a[4]));
            let lamports: [u64; 6] = std::array::from_fn(|i| num(&a[5 + i]));
            let min_out: [u64; 6] = std::array::from_fn(|i| num(&a[11 + i]));
            let mut ixs = vec![];
            match (o.create, o.top_up) {
                (Some(_), Some(_)) => die("--create or --top-up, not both"),
                (Some(_), None) if n != c.next_number => die(format!("the next card is number {}, not {n}", c.next_number)),
                (Some(l), None) => ixs.push(create_card_ix(&h, n, l)),
                (None, Some(l)) => ixs.push(top_up_ix(&h, n, l)),
                (None, None) => {}
            }
            if (0..6).any(|i| lamports[i] > 0 && min_out[i] == 0) {
                die("every leg with SOL waiting needs a minimum over zero")
            }
            ixs.push(place_order_ix(&h, n, &buyer, lamports, min_out, num(&a[17]), num(&a[18])));
            emit(&h, ixs, &a[19], &o);
        }
        Some("fill") => {
            need(8);
            let (buyer, legs, leg): (Pubkey, Legs, usize) = (key(&a[1]), cfg(&a[2]).legs, num(&a[5]));
            let c = decode_card(&b64(&a[3])).unwrap_or_else(|e| die(e));
            let r = decode_order(&b64(&a[4])).unwrap_or_else(|e| die(e));
            if leg >= legs.mints.len() {
                die("LEG is 0 to 5")
            }
            if r.card != card(c.number) {
                die("the order is for another card")
            }
            if r.buyer != buyer {
                die(format!("the order names {} as its buyer", r.buyer))
            }
            let min_fee: u64 = num(&a[6]);
            if r.fee_per_leg < min_fee {
                die(format!("the order pays {} lamports a leg, not {min_fee}", r.fee_per_leg))
            }
            let (amount_in, order_min) = r.fill(leg, c.pending[leg]).unwrap_or_else(|| die(format!("nothing is left to swap on leg {leg}")));
            // The swap has to meet both minimums: the holder's, checked by the card
            // program, and the one inside the route, checked by Jupiter.
            let route = checked_route(&o, &a[7], c.number, leg, &legs, false, amount_in, |r| order_min.max(min_out_floor(r.quoted_out, r.quoted_out, r.slippage_bps as u64)));
            if route.quoted_out < order_min {
                die(format!("the route quotes {} and the order asks for at least {order_min}", route.quoted_out))
            }
            if !units_given {
                o.units = 1_000_000;
            }
            emit(&buyer, fill_leg_ixs(&buyer, &r.holder, c.number, leg, min_fee, &legs, &JUPITER, &route), &a[8], &o);
        }
        Some("tidy") => {
            need(6);
            let buyer = key(&a[1]);
            emit(&buyer, vec![tidy_ix(&buyer, &key(&a[2]), num(&a[3]), &key(&a[4]), &key(&a[5]))], &a[6], &o);
        }
        Some("close-order") => {
            need(4);
            let who = key(&a[1]);
            emit(&who, vec![close_order_ix(&who, &key(&a[2]), num(&a[3]))], &a[4], &o);
        }
        Some("read-sell-order") => {
            need(1);
            let r = decode_sell_order(&b64(&a[1])).unwrap_or_else(|e| die(e));
            println!(
                "{}",
                serde_json::json!({
                    "card": r.card.to_string(), "holder": r.holder.to_string(), "buyer": r.buyer.to_string(), "tokens": r.tokens,
                    "min_sol": r.min_sol, "expires_at": r.expires_at, "fee_per_leg": r.fee_per_leg,
                })
            );
        }
        Some("place-sell-order") => {
            need(25);
            let (h, legs, n, buyer): (Pubkey, Legs, u64, Pubkey) = (key(&a[1]), cfg(&a[2]).legs, num(&a[3]), key(&a[4]));
            let six = |at: usize| -> [u64; 6] { std::array::from_fn(|i| num(&a[at + i])) };
            let (tokens, min_sol, held) = (six(5), six(11), six(17));
            if tokens == [0; 6] {
                die("nothing to sell: every TOKENS is 0")
            }
            for i in 0..6 {
                if tokens[i] > 0 && min_sol[i] == 0 {
                    die(format!("leg {i} is for sale and needs a minimum over zero"))
                }
                if tokens[i] > held[i] {
                    die(format!("leg {i}: {} for sale and only {} held", tokens[i], held[i]))
                }
            }
            let mut ixs = if o.replace { vec![close_sell_order_ix(&h, &h, n)] } else { vec![] };
            ixs.push(place_sell_order_ix(&h, n, &buyer, &legs, tokens, min_sol, held, num(&a[23]), num(&a[24])));
            emit(&h, ixs, &a[25], &o);
        }
        Some("sell") => {
            need(8);
            let (buyer, legs, leg): (Pubkey, Legs, usize) = (key(&a[1]), cfg(&a[2]).legs, num(&a[5]));
            let c = decode_card(&b64(&a[3])).unwrap_or_else(|e| die(e));
            let r = decode_sell_order(&b64(&a[4])).unwrap_or_else(|e| die(e));
            if leg >= legs.mints.len() {
                die("LEG is 0 to 5")
            }
            if r.card != card(c.number) {
                die("the sell order is for another card")
            }
            if r.buyer != buyer {
                die(format!("the sell order names {} as its buyer", r.buyer))
            }
            let min_fee: u64 = num(&a[6]);
            if r.fee_per_leg < min_fee {
                die(format!("the sell order pays {} lamports a leg, not {min_fee}", r.fee_per_leg))
            }
            let (amount, order_min) = r.sale(leg, o.held.unwrap_or(c.amounts[leg])).unwrap_or_else(|| die(format!("nothing is left to sell on leg {leg}")));
            // Both minimums, as for `fill`.
            let route = checked_route(&o, &a[7], c.number, leg, &legs, true, amount, |r| order_min.max(min_out_floor(r.quoted_out, r.quoted_out, r.slippage_bps as u64)));
            if route.quoted_out < order_min {
                die(format!("the route quotes {} lamports and the sell order asks for at least {order_min}", route.quoted_out))
            }
            if !units_given {
                o.units = 1_000_000;
            }
            emit(&buyer, sell_leg_ixs(&buyer, &r.holder, c.number, leg, min_fee, &legs, &JUPITER, &route), &a[8], &o);
        }
        Some("tidy-sell") => {
            need(6);
            let buyer = key(&a[1]);
            emit(&buyer, vec![tidy_sell_ix(&buyer, &key(&a[2]), num(&a[3]), &key(&a[4]), &key(&a[5]))], &a[6], &o);
        }
        Some("close-sell-order") => {
            need(4);
            let who = key(&a[1]);
            emit(&who, vec![close_sell_order_ix(&who, &key(&a[2]), num(&a[3]))], &a[4], &o);
        }
        Some("withdraw") => {
            need(6);
            let (h, legs, n, bps, skip): (Pubkey, Legs, u64, u16, u8) = (key(&a[1]), cfg(&a[2]).legs, num(&a[3]), num(&a[4]), num(&a[5]));
            if !units_given {
                // Making six accounts, emptying six and closing the card was seen to pass
                // 400,000 with copied mainnet accounts, and moves with the addresses.
                o.units = 800_000;
            }
            let mut ixs = if o.make_accounts { wallet_ata_ixs(&h, &legs, skip) } else { vec![] };
            let hooks = hook_accounts(&o, &legs, &h, n, skip);
            if bps == 10_000 && skip == 0 {
                // Everything out: the close goes in the same transaction, always.
                ixs.extend(withdraw_all_and_close_ixs(&h, n, &legs, o.burn, &hooks));
            } else {
                ixs.push(withdraw_ix(&h, n, &legs, bps, skip, &hooks));
            }
            emit(&h, ixs, &a[6], &o);
        }
        Some("close") => {
            need(4);
            let (h, legs, n): (Pubkey, Legs, u64) = (key(&a[1]), cfg(&a[2]).legs, num(&a[3]));
            if !units_given {
                o.units = 800_000; // as for `withdraw`
            }
            let mut ixs = if o.make_accounts { wallet_ata_ixs(&h, &legs, 0) } else { vec![] };
            let hooks = hook_accounts(&o, &legs, &h, n, 0);
            ixs.extend(withdraw_all_and_close_ixs(&h, n, &legs, o.burn, &hooks));
            emit(&h, ixs, &a[4], &o);
        }
        Some("transfer") => {
            need(12);
            let (h, r, legs, n): (Pubkey, Pubkey, Legs, u64) = (key(&a[1]), key(&a[2]), cfg(&a[3]).legs, num(&a[4]));
            let min_tokens: [u64; 6] = std::array::from_fn(|i| num(&a[5 + i]));
            // A paused token cannot be moved out of the card, and the program cannot
            // see a pause. The recipient is told here, before signing.
            for i in 0..legs.mints.len() {
                if min_tokens[i] > 0 && leg_facts(&o, &legs, i).paused {
                    die(format!("leg {i}'s token is paused by its issuer: the card's {} could not be taken out today. Set MIN{i} to 0 to accept the card anyway", legs.mints[i]));
                }
            }
            let mut ixs = vec![];
            if o.pay > 0 {
                ixs.push(pay_ix(&r, &h, o.pay));
            }
            ixs.push(transfer_card_ix(&h, &r, n, &legs, min_tokens, num(&a[11])));
            emit_for(&r, &[h], ixs, &a[12], &o);
        }
        _ => die("commands: addresses, read-config, read-card, ask, create, top-up, deposit-sharp, swap, read-order, place-order, fill, tidy, close-order, ask-sell, read-sell-order, place-sell-order, sell, tidy-sell, close-sell-order, withdraw, close, transfer"),
    }
}
