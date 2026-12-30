//! One card's whole life in LiteSVM against accounts copied from mainnet: the real
//! Jupiter, the real pools and their programs, the real SHARP pool, the real mints,
//! Token, Token-2022, Metaplex and lookup tables. The card program is the deployable
//! build (`.build/deploy/sharp_card.so`), which takes no swap program but Jupiter.
//!
//! Not part of ./test.sh, because it needs a fresh copy of mainnet:
//!
//!   python3 scripts/copy_mainnet.py PATH_TO/card_tx DIR
//!   CARD_E2E_DIR=DIR cargo test --manifest-path tools/card_client/Cargo.toml \
//!     --test mainnet_copy -- --ignored --nocapture
//!
//! CARD_E2E_ANY_POOL=1 passes `--allow-unknown-pools` to `card_tx swap`, for a copy
//! made with `--dexes any`.
//!
//! Every transaction but `initialize` and the two `check_card` probes is built by
//! running `card_tx`. The keys are made for the run and thrown away. What is not from
//! mainnet: the card program itself, the wallets and their SOL, the SHARP the holder
//! puts in with `deposit_sharp` (written into the holder's account), and one small
//! lookup table of the addresses card transactions repeat.

use {
    anchor_lang::solana_program::{
        instruction::{AccountMeta, Instruction},
        pubkey::Pubkey,
    },
    base64::{engine::general_purpose::STANDARD, Engine},
    card_client::*,
    litesvm::{types::TransactionMetadata, LiteSVM},
    serde_json::Value,
    sharp_card::{LEGS, SHARP_LEG, WSOL_MINT},
    solana_account::Account,
    solana_keypair::Keypair,
    solana_message::VersionedMessage,
    solana_signer::Signer,
    solana_transaction::versioned::VersionedTransaction,
    std::path::PathBuf,
};

const SOL: u64 = 1_000_000_000;
const LOADER: Pubkey = anchor_lang::solana_program::bpf_loader_upgradeable::ID;
const TABLES: Pubkey = anchor_lang::pubkey!("AddressLookupTab1e1111111111111111111111111");
const CLOCK: Pubkey = anchor_lang::pubkey!("SysvarC1ock11111111111111111111111111111111");
const MAX_UNITS: u64 = 1_400_000;
const NAMES: [&str; LEGS] = ["SPCXx", "HOODx", "ANTx", "RKLB", "PLTRx", "SHARP"];

fn dir() -> PathBuf {
    std::env::var("CARD_E2E_DIR").expect("set CARD_E2E_DIR to a directory made by scripts/copy_mainnet.py").into()
}
fn read_json(p: PathBuf) -> Value {
    serde_json::from_str(&std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))).unwrap()
}
fn key(s: &str) -> Pubkey {
    s.parse().unwrap()
}

struct Run {
    svm: LiteSVM,
    legs: Legs,
    table: Pubkey,
}

impl Run {
    fn data(&self, k: &Pubkey) -> Vec<u8> {
        self.svm.get_account(k).map(|a| a.data).unwrap_or_default()
    }
    fn b64(&self, k: &Pubkey) -> String {
        STANDARD.encode(self.data(k))
    }
    fn lamports(&self, k: &Pubkey) -> u64 {
        self.svm.get_account(k).map(|a| a.lamports).unwrap_or(0)
    }
    fn tokens(&self, wallet: &Pubkey, leg: usize) -> u64 {
        let d = self.data(&ata(wallet, &self.legs.mints[leg], &self.legs.programs[leg]));
        if d.len() < 72 { 0 } else { u64::from_le_bytes(d[64..72].try_into().unwrap()) }
    }
    fn holdings(&self, wallet: &Pubkey) -> [u64; LEGS] {
        std::array::from_fn(|i| self.tokens(wallet, i))
    }
    fn hash(&mut self) -> String {
        self.svm.expire_blockhash();
        self.svm.latest_blockhash().to_string()
    }
    fn mint_options(&self) -> Vec<String> {
        (0..LEGS).filter(|i| self.legs.programs[*i] == TOKEN_2022).flat_map(|i| ["--mint".into(), format!("{}={}", self.legs.mints[i], self.b64(&self.legs.mints[i]))]).collect()
    }
    fn table_option(&self, t: &Pubkey) -> [String; 2] {
        ["--table".into(), format!("{t}={}", self.b64(t))]
    }

    /// Signs what card_tx printed and sends it into the local chain.
    fn sign_and_send(&mut self, step: &str, printed: &Value, signers: &[&Keypair]) -> Result<TransactionMetadata, String> {
        let raw = STANDARD.decode(printed["transaction"].as_str().unwrap()).unwrap();
        let message: VersionedMessage = bincode::deserialize(&raw[1 + 64 * raw[0] as usize..]).unwrap();
        let tx = VersionedTransaction::try_new(message, signers).unwrap();
        let bytes = bincode::serialize(&tx).unwrap().len();
        assert_eq!(bytes as u64, printed["bytes"].as_u64().unwrap());
        match self.svm.send_transaction(tx) {
            Ok(m) => {
                println!("RAN    {step} | {} units | {bytes} of {MAX_TX_BYTES} bytes | {} of {MAX_TX_ACCOUNTS} accounts", m.compute_units_consumed, printed["accounts"]);
                Ok(m)
            }
            Err(e) => {
                println!("FAILED {step} | {:?} | {} units | {bytes} bytes", e.err, e.meta.compute_units_consumed);
                for l in e.meta.logs.iter().rev().take(25).rev() {
                    println!("         {l}");
                }
                Err(format!("{:?}", e.err))
            }
        }
    }

    fn library(&mut self, step: &str, ixs: &[Instruction], payer: &Keypair) -> Result<TransactionMetadata, String> {
        self.svm.expire_blockhash();
        let mut all = budget_ixs(1_000_000, 0);
        all.extend_from_slice(ixs);
        let tx = unsigned_tx(&payer.pubkey(), &all, self.svm.latest_blockhash().to_bytes(), &[]).unwrap();
        let v = serde_json::json!({"transaction": tx.base64(), "bytes": tx.bytes.len(), "accounts": tx.accounts});
        self.sign_and_send(step, &v, &[payer])
    }

    /// `check_card` passes with exactly these numbers and fails with one more of any.
    fn check(&mut self, n: u64, held: [u64; LEGS], pending: u64) {
        let payer = Keypair::new();
        self.svm.airdrop(&payer.pubkey(), SOL).unwrap();
        let mut asks = vec![(true, held, pending), (false, held, pending + 1)];
        asks.extend((0..LEGS).map(|i| {
            let mut more = held;
            more[i] += 1;
            (false, more, pending)
        }));
        for (good, tokens, p) in asks {
            self.svm.expire_blockhash();
            let ix = check_card_ix(n, &self.legs, tokens, p);
            let tx = unsigned_tx(&payer.pubkey(), &[ix], self.svm.latest_blockhash().to_bytes(), &[]).unwrap();
            let message: VersionedMessage = bincode::deserialize(&tx.bytes[65..]).unwrap();
            let r = self.svm.send_transaction(VersionedTransaction::try_new(message, &[&payer]).unwrap());
            assert_eq!(r.is_ok(), good, "check_card with {tokens:?} and {p}");
        }
        let c = decode_card(&self.data(&card(n))).unwrap();
        assert_eq!((c.pending.iter().sum::<u64>(), c.amounts), (pending, held), "the card's own records");
        println!("       check_card: holds exactly {held:?}, waiting {pending}; one more of anything is refused");
    }
}

impl Run {
    /// The same Jupiter instruction sent by a plain wallet, with no card program in the
    /// transaction: the card and its token accounts are swapped for the wallet's. Tells
    /// whether a failed leg is about the card program or about the copied pools. Nothing
    /// is kept: it is only simulated. `slots` moves the clock for the attempt.
    fn without_the_card(&mut self, answer: &Value, n: u64, leg: usize, slots: i64, tables: &[String]) -> String {
        let w = Keypair::new();
        self.svm.airdrop(&w.pubkey(), 10 * SOL).unwrap();
        let route = route_from_jupiter_with(&answer.to_string(), n, leg, &self.legs, true).unwrap();
        let mut mints = vec![(WSOL_MINT, TOKEN), (self.legs.mints[leg], self.legs.programs[leg])];
        mints.extend(route.between.iter().copied());
        let mut ixs = budget_ixs(1_400_000, 0);
        for (m, p) in &mints {
            ixs.push(create_ata_ix(&w.pubkey(), &w.pubkey(), m, p));
        }
        ixs.push(pay_ix(&w.pubkey(), &ata(&w.pubkey(), &WSOL_MINT, &TOKEN), route.in_amount));
        ixs.push(Instruction { program_id: TOKEN, accounts: vec![AccountMeta::new(ata(&w.pubkey(), &WSOL_MINT, &TOKEN), false)], data: vec![17] });
        let c = card(n);
        let accounts = route
            .accounts
            .iter()
            .map(|m| {
                let mut m = m.clone();
                if m.pubkey == c {
                    m = AccountMeta::new(w.pubkey(), true);
                }
                for (mint, p) in &mints {
                    if m.pubkey == ata(&c, mint, p) {
                        m.pubkey = ata(&w.pubkey(), mint, p);
                    }
                }
                m
            })
            .collect();
        ixs.push(Instruction { program_id: JUPITER, accounts, data: route.data.clone() });
        let tables: Vec<(Pubkey, Vec<Pubkey>)> = tables.iter().map(|t| (key(t), lookup_table_addresses(&self.data(&key(t))))).collect();
        let clock = self.svm.get_account(&CLOCK).unwrap();
        let mut moved = clock.clone();
        let slot = (u64::from_le_bytes(moved.data[..8].try_into().unwrap()) as i64 + slots) as u64;
        moved.data[..8].copy_from_slice(&slot.to_le_bytes());
        self.svm.set_account(CLOCK, moved).unwrap();
        self.svm.expire_blockhash();
        let tx = unsigned_tx(&w.pubkey(), &ixs, self.svm.latest_blockhash().to_bytes(), &tables).unwrap();
        let message: VersionedMessage = bincode::deserialize(&tx.bytes[65..]).unwrap();
        let out = match self.svm.simulate_transaction(VersionedTransaction::try_new(message, &[&w]).unwrap()) {
            Ok(i) => format!("runs, {} units", i.meta.compute_units_consumed),
            Err(e) => format!("fails too, {:?}", e.err),
        };
        self.svm.set_account(CLOCK, clock).unwrap();
        out
    }
}

/// Runs card_tx and gives what it printed, or why it refused.
fn card_tx(args: &[String]) -> Result<Value, String> {
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_card_tx")).args(args).output().unwrap();
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr).trim().to_string());
    }
    Ok(serde_json::from_slice(&o.stdout).unwrap())
}
fn args(a: &[&dyn std::fmt::Display]) -> Vec<String> {
    a.iter().map(|x| x.to_string()).collect()
}

fn account(a: &Value) -> Account {
    Account {
        lamports: a["lamports"].as_u64().unwrap(),
        data: STANDARD.decode(a["data"].as_str().unwrap()).unwrap(),
        owner: key(a["owner"].as_str().unwrap()),
        executable: a["executable"].as_bool().unwrap(),
        rent_epoch: u64::MAX,
    }
}

fn load(state: &Value) -> LiteSVM {
    let accounts = state["accounts"].as_object().unwrap();
    let mut svm = LiteSVM::new().with_mainnet_features().with_log_bytes_limit(None);
    let get = |k: &str| account(&accounts[k]);
    // The clock first (a program cannot be newer than it), then everything that is not
    // a program (program data among it), then the programs.
    svm.set_account(CLOCK, get(&CLOCK.to_string())).unwrap();
    for programs in [false, true] {
        for k in accounts.keys().filter(|k| **k != CLOCK.to_string()) {
            let a = get(k);
            if a.executable == programs && a.owner != anchor_lang::pubkey!("NativeLoader1111111111111111111111111111111") {
                svm.set_account(key(k), a).unwrap_or_else(|e| panic!("cannot load {k}: {e:?}"));
            }
        }
    }
    svm
}

#[test]
#[ignore = "needs a copy of mainnet made by scripts/copy_mainnet.py"]
fn a_whole_card_life_on_copied_mainnet_state() {
    let state = read_json(dir().join("state.json"));
    let any_pool = std::env::var("CARD_E2E_ANY_POOL").is_ok();
    let mut svm = load(&state);
    println!("mainnet copy at slots {}", state["slots"]);

    // The deployable build, with a throwaway key as upgrade authority.
    let so = std::env::var("SHARP_CARD_OUT").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.build"));
    svm.add_program(PROGRAM_ID, &std::fs::read(so.join("deploy/sharp_card.so")).expect("run ./test.sh first")).unwrap();
    let (admin, holder, buyer) = (Keypair::new(), Keypair::new(), Keypair::new());
    let program_data = Pubkey::find_program_address(&[PROGRAM_ID.as_ref()], &LOADER).0;
    let mut pd = svm.get_account(&program_data).unwrap();
    pd.data[12] = 1;
    pd.data[13..45].copy_from_slice(admin.pubkey().as_ref());
    svm.set_account(program_data, pd).unwrap();
    for k in [&admin, &holder, &buyer] {
        svm.airdrop(&k.pubkey(), 20 * SOL).unwrap();
    }

    let mints = [
        "Xs3oZwbHvqis4NYcf4YKWmEia2eC84wSiVrcYcTqpH8",
        "XsvNBAYkrDRNhA7wPHQfX3ZUXZyZLdnCQDfHZ56bzpg",
        "XsYzw7XHj8K2WHeoeNQVyevMmzjzXfcJ8tQ4FmdN1DL",
        "RKLBnAXGqv31iZomqsuAWkQm1aqC7JwwvbCfzGdqAhz",
        "XsoBhf2ufR8fTyNSjqfU71DYGaE6Z3SUGAidpzriAA4",
        "96GQHCU6vBhgqzpv3ceYH1rdGMQFmJg6KwdSBimKgTWb",
    ]
    .map(key);
    let legs = Legs { mints, programs: [TOKEN_2022, TOKEN_2022, TOKEN_2022, TOKEN_2022, TOKEN_2022, TOKEN] };

    // A lookup table of the addresses card transactions repeat.
    let table = Pubkey::new_unique();
    let mut t = vec![0u8; 56];
    t[0] = 1;
    t[4..12].copy_from_slice(&u64::MAX.to_le_bytes());
    for a in common_addresses(&legs) {
        t.extend_from_slice(a.as_ref());
    }
    svm.set_account(table, Account { lamports: SOL, data: t, owner: TABLES, executable: false, rent_epoch: u64::MAX }).unwrap();

    let mut r = Run { svm, legs, table };
    let (h, b) = (holder.pubkey(), buyer.pubkey());
    let n = 1u64;
    let c = card(n);

    // initialize
    let init = initialize_ix(&admin.pubkey(), &r.legs, "https://cards.example/c/");
    r.library("initialize", &[init], &admin).unwrap();
    let cfg = r.b64(&config());
    let view = decode_config(&r.data(&config())).unwrap();
    assert_eq!((view.legs.mints, view.legs.programs, view.next_number), (mints, r.legs.programs, 1));

    let mut held = [0u64; LEGS];
    let mut failed: Vec<String> = vec![];
    let pay = [state["first"].as_u64().unwrap(), state["second"].as_u64().unwrap()];
    for round in 1..=2usize {
        let lamports = pay[round - 1];
        let hash = r.hash();
        if round == 1 {
            let v = card_tx(&args(&[&"create", &h, &cfg, &lamports, &hash])).unwrap();
            r.sign_and_send("create", &v, &[&holder]).unwrap();
        } else {
            let v = card_tx(&args(&[&"top-up", &h, &n, &lamports, &hash])).unwrap();
            r.sign_and_send("top_up", &v, &[&holder]).unwrap();
        }
        let mut pending = decode_card(&r.data(&c)).unwrap().pending.iter().sum::<u64>();
        r.check(n, held, pending);

        for leg in 0..LEGS {
            let file = dir().join(format!("round{round}_leg{leg}.json"));
            let answer = read_json(file.clone());
            // The pools as they were on mainnet right after this answer, all of one
            // slot, and that slot's clock. Mainnet never saw the swaps of this run.
            for (k, a) in read_json(dir().join(format!("round{round}_leg{leg}.accounts.json"))).as_object().unwrap() {
                let a = account(a);
                if !a.executable {
                    r.svm.set_account(key(k), a).unwrap();
                }
            }
            let num = |v: &Value| v.as_str().unwrap().parse::<u64>().unwrap();
            let amount = num(&answer["quote"]["inAmount"]);
            let quoted = num(&answer["quote"]["outAmount"]);
            let min_out = min_out_floor(quoted, num(&answer["second_quote"]["outAmount"]), 100);
            let route: Vec<&str> = answer["quote"]["routePlan"].as_array().unwrap().iter().map(|p| p["swapInfo"]["label"].as_str().unwrap()).collect();
            let step = format!("swap round {round} {} via {}", NAMES[leg], route.join(" + "));
            let hash = r.hash();
            let mut a = args(&[&"swap", &h, &cfg, &n, &leg, &amount, &min_out, &file.display(), &hash]);
            for t in answer["addressLookupTableAddresses"].as_array().unwrap() {
                a.extend(r.table_option(&key(t.as_str().unwrap())));
            }
            let with_common = [a.clone(), r.table_option(&r.table).to_vec()].concat();
            if any_pool {
                a.push("--allow-unknown-pools".into());
            }
            let printed = match card_tx(&a) {
                Err(e) if e.contains("byte limit") => {
                    println!("       without the card program's own lookup table: {}", e.lines().last().unwrap_or(""));
                    let mut a = with_common;
                    if any_pool {
                        a.push("--allow-unknown-pools".into());
                    }
                    card_tx(&a)
                }
                other => other,
            };
            let printed = match printed {
                Ok(v) => v,
                Err(e) => {
                    println!("COULD NOT RUN {step} | card_tx: {e}");
                    failed.push(step);
                    continue;
                }
            };
            let Ok(meta) = r.sign_and_send(&step, &printed, &[&holder]) else {
                failed.push(step);
                let tables: Vec<String> = answer["addressLookupTableAddresses"].as_array().unwrap().iter().map(|t| t.as_str().unwrap().to_string()).collect();
                for slots in [0, 1, -1] {
                    println!("       the same route from a plain wallet, clock moved {slots} slots: {}", r.without_the_card(&answer, n, leg, slots, &tables));
                }
                r.check(n, held, pending);
                continue;
            };
            let now = r.holdings(&c);
            let got = now[leg] - held[leg];
            println!(
                "       {amount} lamports in, {got} out, quoted {quoted}, least accepted {min_out}, {:.1}% of the {MAX_UNITS} unit maximum",
                meta.compute_units_consumed as f64 * 100.0 / MAX_UNITS as f64
            );
            assert!(got >= min_out);
            held[leg] = now[leg];
            assert_eq!(held, now, "no other leg moved");
            pending -= amount;
            assert_eq!(r.data(&ata(&c, &WSOL_MINT, &TOKEN)).get(64..72).map(|x| x.to_vec()).unwrap_or(vec![0; 8]), vec![0; 8], "no wrapped SOL left");
            r.check(n, held, pending);
        }

        if round == 1 {
            // The holder's own SHARP, written into the holder's account.
            let amount = 5_000_000_000u64;
            let mut d = vec![0u8; 165];
            d[..32].copy_from_slice(mints[SHARP_LEG].as_ref());
            d[32..64].copy_from_slice(h.as_ref());
            d[64..72].copy_from_slice(&(amount + 7).to_le_bytes());
            d[108] = 1;
            r.svm.set_account(ata(&h, &mints[SHARP_LEG], &TOKEN), Account { lamports: 2_039_280, data: d, owner: TOKEN, executable: false, rent_epoch: u64::MAX }).unwrap();
            let hash = r.hash();
            let v = card_tx(&args(&[&"deposit-sharp", &h, &cfg, &n, &amount, &hash])).unwrap();
            r.sign_and_send("deposit_sharp", &v, &[&holder]).unwrap();
            held[SHARP_LEG] += amount;
            assert_eq!(r.tokens(&h, SHARP_LEG), 7);
            r.check(n, held, pending);
        }
    }

    // A quarter out. The wallet's token accounts are made first, in their own
    // transaction, if they do not fit in the same one.
    let pending = decode_card(&r.data(&c)).unwrap().pending.iter().sum::<u64>();
    let mints_opt = r.mint_options();
    let hash = r.hash();
    let base = [args(&[&"withdraw", &h, &cfg, &n, &2500, &0, &hash]), mints_opt.clone()].concat();
    let made = [base.clone(), vec!["--make-accounts".into()]].concat();
    let v = card_tx(&made).or_else(|e| {
        println!("       withdraw with --make-accounts, no table: {e}");
        card_tx(&[made, r.table_option(&r.table).to_vec()].concat())
    });
    let before = r.holdings(&h);
    r.sign_and_send("withdraw 25% (makes six wallet accounts)", &v.unwrap(), &[&holder]).unwrap();
    let after = r.holdings(&h);
    for i in 0..LEGS {
        let out = held[i] / 4;
        assert_eq!(after[i] - before[i], out, "{}", NAMES[i]);
        held[i] -= out;
    }
    assert_eq!(r.holdings(&c), held);
    let mut pending = pending - pending / 4;
    if failed.is_empty() {
        assert_eq!(pending, 0);
    } else {
        pending = decode_card(&r.data(&c)).unwrap().pending.iter().sum::<u64>();
    }
    r.check(n, held, pending);

    // transfer_card, the buyer paying 2 SOL in the same transaction.
    let price = 2 * SOL;
    let hash = r.hash();
    let mut a = args(&[&"transfer", &h, &b, &cfg, &n]);
    a.extend(held.iter().map(|x| x.to_string()));
    a.extend(args(&[&pending, &hash, &"--pay", &price]));
    a.extend(mints_opt.clone());
    let v = card_tx(&a).unwrap();
    let (h0, b0) = (r.lamports(&h), r.lamports(&b));
    let nft_rent = r.lamports(&nft_token(&h, n));
    r.sign_and_send("transfer_card with a 2 SOL payment", &v, &[&buyer, &holder]).unwrap();
    assert_eq!(r.lamports(&h), h0 + price + nft_rent);
    assert!(r.lamports(&b) < b0 - price);
    assert!(r.data(&nft_token(&h, n)).is_empty());
    assert_eq!(r.data(&nft_token(&b, n))[64..72], 1u64.to_le_bytes());
    r.check(n, held, pending);

    // The old holder can take nothing now.
    let hash = r.hash();
    let v = card_tx(&[args(&[&"withdraw", &h, &cfg, &n, &100, &0, &hash]), mints_opt.clone()].concat()).unwrap();
    println!("       expected refusal next:");
    r.sign_and_send("withdraw by the old holder", &v, &[&holder]).unwrap_err();

    // The new holder takes everything and the card closes, in one transaction.
    let hash = r.hash();
    let a = [args(&[&"withdraw", &b, &cfg, &n, &10000, &0, &hash]), mints_opt].concat();
    let made = [a.clone(), vec!["--make-accounts".into()]].concat();
    let printed = card_tx(&made).or_else(|e| {
        println!("       withdraw all, make accounts and close, no table: {e}");
        card_tx(&[made, r.table_option(&r.table).to_vec()].concat())
    });
    let printed = match printed {
        Ok(v) => v,
        Err(e) => {
            println!("       ... with the table: {e}");
            let ixs = wallet_ata_ixs(&b, &r.legs, 0);
            r.library("the buyer's six wallet accounts", &ixs, &buyer).unwrap();
            let hash = r.hash();
            let mut a = a;
            a[6] = hash;
            card_tx(&a).or_else(|e| {
                println!("       withdraw all and close, no table: {e}");
                card_tx(&[a, r.table_option(&r.table).to_vec()].concat())
            })
            .unwrap()
        }
    };
    r.sign_and_send("withdraw 100% and close_card (new holder)", &printed, &[&buyer]).unwrap();
    assert_eq!(r.holdings(&b), held, "everything the card held is in the new holder's wallet");
    for i in 0..LEGS {
        assert_eq!(r.lamports(&ata(&c, &mints[i], &r.legs.programs[i])), 0);
    }
    assert_eq!(r.lamports(&ata(&c, &WSOL_MINT, &TOKEN)), 0);
    assert_eq!((r.lamports(&c), r.lamports(&nft_token(&b, n))), (0, 0));
    let view = decode_config(&r.data(&config())).unwrap();
    assert_eq!((view.open_cards, view.next_number), (0, 2));
    println!("       the card, its token accounts and the NFT are gone; open cards 0");
    assert!(failed.is_empty(), "swaps that did not run: {failed:#?}");
}
