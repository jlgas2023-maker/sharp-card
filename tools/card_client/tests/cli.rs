//! Runs the `card_tx` command the way a person would and reads the transactions it
//! prints. Nothing here touches the network.

use {
    anchor_lang::{solana_program::pubkey::Pubkey, AccountSerialize, Discriminator},
    base64::Engine,
    card_client::*,
    solana_message::VersionedMessage,
    std::process::Command,
};

fn b64(d: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(d)
}

fn legs() -> Legs {
    let k = |s: &str| s.parse::<Pubkey>().unwrap();
    Legs {
        mints: [
            k("Xs3oZwbHvqis4NYcf4YKWmEia2eC84wSiVrcYcTqpH8"),
            k("XsvNBAYkrDRNhA7wPHQfX3ZUXZyZLdnCQDfHZ56bzpg"),
            k("XsYzw7XHj8K2WHeoeNQVyevMmzjzXfcJ8tQ4FmdN1DL"),
            k("RKLBnAXGqv31iZomqsuAWkQm1aqC7JwwvbCfzGdqAhz"),
            k("XsoBhf2ufR8fTyNSjqfU71DYGaE6Z3SUGAidpzriAA4"),
            k("JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN"),
        ],
        programs: [TOKEN_2022, TOKEN_2022, TOKEN_2022, TOKEN_2022, TOKEN_2022, TOKEN],
    }
}

fn config_b64() -> String {
    config_for(&legs())
}

fn config_for(l: &Legs) -> String {
    let cfg = sharp_card::Config {
        bump: 1,
        mints: l.mints,
        token_programs: l.programs,
        collection_mint: collection_mint(),
        next_number: 2,
        open_cards: 1,
        base_uri: "https://cards.example/c/".into(),
    };
    let mut d = vec![];
    cfg.try_serialize(&mut d).unwrap();
    b64(&d)
}

const BLOCKHASH: &str = "4vJ9JU1bJJE96FWSJKvHsmmFADCg4gpZQff4P3bkLKi";

/// Runs card_tx. Ok = what it printed, Err = what it complained about.
fn run(args: &[&str]) -> Result<serde_json::Value, String> {
    let out = Command::new(env!("CARGO_BIN_EXE_card_tx")).args(args).output().unwrap();
    if out.status.success() {
        Ok(serde_json::from_slice(&out.stdout).unwrap())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

/// The card program instructions of a printed transaction, as their first 8 bytes and
/// the rest, and the number of signature slots.
fn card_ixs(v: &serde_json::Value) -> (Vec<(Vec<u8>, Vec<u8>)>, usize, Vec<Pubkey>) {
    let bytes = base64::engine::general_purpose::STANDARD.decode(v["transaction"].as_str().unwrap()).unwrap();
    let n = bytes[0] as usize;
    assert!(bytes[1..1 + 64 * n].iter().all(|b| *b == 0), "nothing is signed");
    let msg: VersionedMessage = bincode::deserialize(&bytes[1 + 64 * n..]).unwrap();
    let keys = msg.static_account_keys().to_vec();
    assert_eq!(msg.header().num_required_signatures as usize, n);
    let ixs = msg
        .instructions()
        .iter()
        .filter(|ix| keys[ix.program_id_index as usize] == PROGRAM_ID)
        .map(|ix| (ix.data[..8].to_vec(), ix.data[8..].to_vec()))
        .collect();
    (ixs, n, keys)
}

/// A Token-2022 mint account: plain, paused, or with a transfer hook.
fn mint(paused: bool, hook: Option<Pubkey>) -> String {
    let mut d = vec![0u8; 166];
    d[45] = 1;
    d[165] = 1;
    d.extend_from_slice(&26u16.to_le_bytes());
    d.extend_from_slice(&33u16.to_le_bytes());
    d.extend_from_slice(&[7u8; 32]);
    d.push(paused as u8);
    if let Some(h) = hook {
        d.extend_from_slice(&14u16.to_le_bytes());
        d.extend_from_slice(&64u16.to_le_bytes());
        d.extend_from_slice(&[7u8; 32]);
        d.extend_from_slice(h.as_ref());
    }
    b64(&d)
}

fn mint_args(l: &Legs, special: usize, data: &str) -> Vec<String> {
    (0..5).flat_map(|i| ["--mint".to_string(), format!("{}={}", l.mints[i], if i == special { data.to_string() } else { mint(false, None) })]).collect()
}

#[test]
fn everything_out_is_always_one_transaction_with_the_close() {
    let l = legs();
    let h = Pubkey::new_unique().to_string();
    let cfg = config_b64();
    let plain = mint_args(&l, 9, "");
    let plain: Vec<&str> = plain.iter().map(String::as_str).collect();
    let withdraw = sharp_card::instruction::Withdraw::DISCRIMINATOR.to_vec();
    let close = sharp_card::instruction::CloseCard::DISCRIMINATOR.to_vec();
    // `withdraw ... 10000 0` is a withdrawal and a close, with the burn.
    let v = run(&[&["withdraw", &h, &cfg, "1", "10000", "0", BLOCKHASH][..], &plain].concat()).unwrap();
    let (ixs, signers, _) = card_ixs(&v);
    assert_eq!(ixs.iter().map(|i| i.0.clone()).collect::<Vec<_>>(), vec![withdraw.clone(), close.clone()]);
    assert_eq!((ixs[1].1.clone(), signers), (vec![1], 1));
    // `close` is the same pair; --no-burn closes without asking Metaplex.
    let v = run(&[&["close", &h, &cfg, "1", BLOCKHASH, "--no-burn"][..], &plain].concat()).unwrap();
    let (ixs, _, _) = card_ixs(&v);
    assert_eq!(ixs.iter().map(|i| i.0.clone()).collect::<Vec<_>>(), vec![withdraw.clone(), close]);
    assert_eq!(ixs[1].1, vec![0]);
    // Making the wallet's accounts, taking everything out and closing used 399,567 units
    // with copied mainnet accounts, so the limit asked for is well over that.
    let units = |v: &serde_json::Value| -> u32 {
        let bytes = base64::engine::general_purpose::STANDARD.decode(v["transaction"].as_str().unwrap()).unwrap();
        let msg: VersionedMessage = bincode::deserialize(&bytes[1 + 64 * bytes[0] as usize..]).unwrap();
        let limit = msg.instructions().iter().find(|ix| ix.data.len() == 5 && ix.data[0] == 2).unwrap();
        u32::from_le_bytes(limit.data[1..].try_into().unwrap())
    };
    let whole = run(&[&["withdraw", &h, &cfg, "1", "10000", "0", BLOCKHASH][..], &plain].concat()).unwrap();
    assert_eq!((units(&whole), units(&v)), (800_000, 800_000));

    // A part, or everything but one leg, is a withdrawal alone.
    for (bps, skip) in [("2500", "0"), ("10000", "4")] {
        let (ixs, _, _) = card_ixs(&run(&[&["withdraw", &h, &cfg, "1", bps, skip, BLOCKHASH][..], &plain].concat()).unwrap());
        assert_eq!(ixs.iter().map(|i| i.0.clone()).collect::<Vec<_>>(), vec![withdraw.clone()]);
    }
    // Without the mints' data nothing is built, unless the check is waived.
    assert!(run(&["withdraw", &h, &cfg, "1", "2500", "0", BLOCKHASH]).unwrap_err().contains("--mint"));
    run(&["withdraw", &h, &cfg, "1", "2500", "0", BLOCKHASH, "--no-mint-check"]).unwrap();
    // A leg that is skipped needs no mint data.
    run(&[&["withdraw", &h, &cfg, "1", "2500", "1", BLOCKHASH][..], &plain[2..]].concat()).unwrap();
}

#[test]
fn a_mint_with_a_hook_gets_its_accounts() {
    let l = legs();
    let h = Pubkey::new_unique();
    let cfg = config_b64();
    let (hook, fixed) = (Pubkey::new_unique(), Pubkey::new_unique());
    let args = mint_args(&l, 2, &mint(false, Some(hook)));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let hs = h.to_string();
    let base = [&["withdraw", &hs, &cfg, "1", "2500", "0", BLOCKHASH][..], &args].concat();
    // The hook's list account was not passed: refused, with the address to read.
    let e = run(&base).unwrap_err();
    assert!(e.contains("--hook-list") && e.contains(&hook_list_address(&l.mints[2], &hook).to_string()), "{e}");
    // A list of one fixed account (Token-2022 itself would do as well).
    let mut list = vec![105, 37, 101, 197, 75, 251, 102, 26];
    list.extend_from_slice(&39u32.to_le_bytes());
    list.extend_from_slice(&1u32.to_le_bytes());
    list.push(0);
    list.extend_from_slice(fixed.as_ref());
    list.extend_from_slice(&[0, 1]);
    let arg = format!("{}={}", l.mints[2], b64(&list));
    let v = run(&[&base[..], &["--hook-list", &arg]].concat()).unwrap();
    let (_, signers, keys) = card_ixs(&v);
    assert_eq!(signers, 1);
    for k in [fixed, hook, hook_list_address(&l.mints[2], &hook)] {
        assert!(keys.contains(&k));
    }
    // The same for everything out and close.
    // (With three more accounts it needs the lookup table of the common addresses.)
    let mut table = vec![0u8; 56];
    for k in common_addresses(&l) {
        table.extend_from_slice(k.as_ref());
    }
    let table = format!("{}={}", Pubkey::new_unique(), b64(&table));
    let close = [&["close", &hs, &cfg, "1", BLOCKHASH][..], &args, &["--hook-list", &arg]].concat();
    assert!(run(&close).unwrap_err().contains("--table"));
    let v = run(&[&close[..], &["--table", &table]].concat()).unwrap();
    assert!(card_ixs(&v).2.contains(&fixed));
}

#[test]
fn a_transfer_is_signed_by_both_and_stops_on_a_paused_token() {
    let l = legs();
    let (h, r) = (Pubkey::new_unique(), Pubkey::new_unique());
    let (hs, rs) = (h.to_string(), r.to_string());
    let cfg = config_b64();
    let plain = mint_args(&l, 9, "");
    let plain: Vec<&str> = plain.iter().map(String::as_str).collect();
    let base = ["transfer", &hs, &rs, &cfg, "1", "10", "20", "30", "40", "50", "60", "7000", BLOCKHASH];
    let v = run(&[&base[..], &plain, &["--pay", "5000000"]].concat()).unwrap();
    let (ixs, signers, keys) = card_ixs(&v);
    // Two signature slots: the recipient (who pays) first, then the holder.
    assert_eq!((signers, keys[0], keys[1]), (2, r, h));
    assert_eq!(v["signers"], serde_json::json!([rs, hs]));
    assert_eq!(ixs.len(), 1);
    assert_eq!(ixs[0].0, sharp_card::instruction::TransferCard::DISCRIMINATOR.to_vec());
    let mut want = vec![];
    for n in [10u64, 20, 30, 40, 50, 60, 7000] {
        want.extend_from_slice(&n.to_le_bytes());
    }
    assert_eq!(ixs[0].1, want);
    // The recipient cannot leave the minimums out, and must show the mints.
    assert!(run(&["transfer", &hs, &rs, &cfg, "1", BLOCKHASH]).is_err());
    assert!(run(&base).unwrap_err().contains("--mint"));
    // Leg 3's token is paused: refused while the recipient counts on it.
    let paused = mint_args(&l, 3, &mint(true, None));
    let paused: Vec<&str> = paused.iter().map(String::as_str).collect();
    assert!(run(&[&base[..], &paused].concat()).unwrap_err().contains("paused"));
    let mut zero = base;
    zero[8] = "0";
    run(&[&zero[..], &paused].concat()).unwrap();
}

#[test]
fn a_swap_needs_a_second_quote_that_agrees() {
    let l = legs();
    let h = Pubkey::new_unique().to_string();
    let cfg = config_b64();
    let dir = std::env::temp_dir().join(format!("card_tx_test_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = |name: &str, v: &serde_json::Value| {
        let p = dir.join(name);
        std::fs::write(&p, v.to_string()).unwrap();
        p.to_string_lossy().into_owned()
    };
    for leg in 0..6 {
        let saved = format!("{}/tests/fixtures/route{leg}.json", env!("CARGO_MANIFEST_DIR"));
        let mut answer: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&saved).unwrap()).unwrap();
        // Without the second quote the script writes in.
        answer.as_object_mut().unwrap().remove("second_quote");
        let saved = file("saved.json", &answer);
        let quote = answer["quote"].clone();
        let (out, min_out): (u64, String) = (quote["outAmount"].as_str().unwrap().parse().unwrap(), quote["otherAmountThreshold"].as_str().unwrap().to_string());
        let legs = leg.to_string();
        let args = |f: &str, min: &str| vec!["swap".to_string(), h.clone(), cfg.clone(), "1".into(), legs.clone(), "160000000".into(), min.to_string(), f.to_string(), BLOCKHASH.into()];
        let go = |a: Vec<String>, more: &[&str]| run(&[&a.iter().map(String::as_str).collect::<Vec<_>>()[..], more].concat());
        // An answer with no second quote: refused.
        assert!(go(args(&saved, &min_out), &[]).unwrap_err().contains("no second quote"));
        // With a second quote that agrees, the transaction is built. (No lookup table
        // data is on hand here, so for a route through two or more pools the size limit
        // is what stops it, after every check. A one pool route fits.)
        let second = file("second.json", &quote);
        match go(args(&saved, &min_out), &["--second-quote", &second]) {
            Ok(_) => assert_eq!(quote["routePlan"].as_array().unwrap().len(), 1),
            Err(e) => assert!(e.contains("byte limit"), "{e}"),
        }
        // A second quote 5% higher: the answer being executed is short-changing.
        let mut q = quote.clone();
        q["outAmount"] = (out * 105 / 100).to_string().into();
        let higher = file("higher.json", &q);
        assert!(go(args(&saved, &min_out), &["--second-quote", &higher]).unwrap_err().contains("apart"));
        // The same quote written into the answer file by the script.
        let mut both = answer.clone();
        both["second_quote"] = q;
        let both = file("both.json", &both);
        assert!(go(args(&both, &min_out), &[]).unwrap_err().contains("apart"));
        // The quotes agree but MIN_OUT gives too much away.
        assert!(go(args(&saved, &(out / 2).to_string()), &["--second-quote", &second]).unwrap_err().contains("below"));
        // Another amount than the route was built for.
        let mut a = args(&saved, &min_out);
        a[5] = "150000000".into();
        assert!(go(a, &["--second-quote", &second]).unwrap_err().contains("built to spend"));
    }
    // A made-up small answer goes all the way to a transaction.
    let c = card(1);
    let m = |k: Pubkey, s: bool, w: bool| serde_json::json!({"pubkey": k.to_string(), "isSigner": s, "isWritable": w});
    let leg_account = ata(&c, &l.mints[0], &TOKEN_2022);
    let mut data = JUPITER_ROUTE.to_vec();
    // A route plan of one step: a Manifest pool, 100 percent, token 0 to token 1.
    data.extend_from_slice(&1u32.to_le_bytes());
    data.extend_from_slice(&[0x74, 1, 100, 0, 1]);
    data.extend_from_slice(&160_000_000u64.to_le_bytes());
    data.extend_from_slice(&6_000_000u64.to_le_bytes());
    data.extend_from_slice(&[100, 0, 0]);
    let quote = serde_json::json!({"inputMint": sharp_card::WSOL_MINT.to_string(), "outputMint": l.mints[0].to_string(), "inAmount": "160000000", "outAmount": "5990000"});
    let small = serde_json::json!({
        "setupInstructions": [],
        "swapInstruction": {"programId": JUPITER.to_string(), "data": b64(&data), "accounts": [
            m(TOKEN_2022, false, false), m(c, true, false), m(ata(&c, &sharp_card::WSOL_MINT, &TOKEN), false, true), m(leg_account, false, true),
            m(leg_account, false, true), m(l.mints[0], false, false), m(JUPITER, false, false), m(JUPITER_EVENT_AUTHORITY, false, false), m(JUPITER, false, false),
            m(Pubkey::new_unique(), false, true),
        ]},
        "second_quote": quote,
    });
    let small = file("small.json", &small);
    let v = run(&["swap", &h, &cfg, "1", "0", "160000000", "5900000", &small, BLOCKHASH]).unwrap();
    let (ixs, signers, _) = card_ixs(&v);
    assert_eq!((ixs.len(), signers), (1, 1));
    assert_eq!(ixs[0].0, sharp_card::instruction::SwapLeg::DISCRIMINATOR.to_vec());
    // The same answer with one byte after the fee byte is refused.
    let with_data = |d: &[u8], name: &str| {
        let mut j: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&small).unwrap()).unwrap();
        j["swapInstruction"]["data"] = b64(d).into();
        file(name, &j)
    };
    let mut longer = data.clone();
    longer.push(0);
    let longer = with_data(&longer, "longer.json");
    let e = run(&["swap", &h, &cfg, "1", "0", "160000000", "5900000", &longer, BLOCKHASH]).unwrap_err();
    assert!(e.contains("after the fee byte"), "{e}");
    assert!(run(&["swap", &h, &cfg, "1", "0", "160000000", "5900000", &longer, BLOCKHASH, "--allow-unknown-pools"]).is_err());
    // A pool type the tool cannot read to the byte: refused, unless the caller asks.
    let mut unknown = data.clone();
    unknown[12] = 9;
    let unknown = with_data(&unknown, "unknown.json");
    let e = run(&["swap", &h, &cfg, "1", "0", "160000000", "5900000", &unknown, BLOCKHASH]).unwrap_err();
    assert!(e.contains("cannot read to the byte"), "{e}");
    run(&["swap", &h, &cfg, "1", "0", "160000000", "5900000", &unknown, BLOCKHASH, "--allow-unknown-pools"]).unwrap();
    std::fs::remove_dir_all(&dir).ok();
}

/// The saved live answer for the real SHARP coin (one Meteora DAMM v2 pool) goes all
/// the way to a transaction without `--allow-unknown-pools`.
#[test]
fn the_sharp_leg_swaps_through_its_own_pool() {
    let mut l = legs();
    l.mints[5] = "96GQHCU6vBhgqzpv3ceYH1rdGMQFmJg6KwdSBimKgTWb".parse().unwrap();
    let h = Pubkey::new_unique().to_string();
    let cfg = config_for(&l);
    let saved = format!("{}/tests/fixtures/route_sharp.json", env!("CARGO_MANIFEST_DIR"));
    let answer: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&saved).unwrap()).unwrap();
    let min_out = answer["quote"]["otherAmountThreshold"].as_str().unwrap().to_string();
    // The file carries the second quote the script fetched.
    let v = run(&["swap", &h, &cfg, "1", "5", "200000000", &min_out, &saved, BLOCKHASH]).unwrap();
    let (ixs, signers, keys) = card_ixs(&v);
    assert_eq!((ixs.len(), signers), (1, 1));
    assert_eq!(ixs[0].0, sharp_card::instruction::SwapLeg::DISCRIMINATOR.to_vec());
    assert!(keys.contains(&"DRvr1LEu9F9j3ttFPddWtvGu3arnNRQDtfL8HTDszjbL".parse().unwrap()));
    // The same file is refused for a stock leg, and for a config with another SHARP mint.
    assert!(run(&["swap", &h, &cfg, "1", "0", "200000000", &min_out, &saved, BLOCKHASH]).is_err());
    assert!(run(&["swap", &h, &config_b64(), "1", "5", "200000000", &min_out, &saved, BLOCKHASH]).is_err());
    // One byte after the fee byte: refused, with or without the switch.
    let mut longer = answer.clone();
    let mut d = base64::engine::general_purpose::STANDARD.decode(answer["swapInstruction"]["data"].as_str().unwrap()).unwrap();
    d.push(0);
    longer["swapInstruction"]["data"] = b64(&d).into();
    let dir = std::env::temp_dir().join(format!("card_tx_sharp_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("longer.json");
    std::fs::write(&p, longer.to_string()).unwrap();
    let p = p.to_string_lossy().into_owned();
    let e = run(&["swap", &h, &cfg, "1", "5", "200000000", &min_out, &p, BLOCKHASH]).unwrap_err();
    assert!(e.contains("after the fee byte"), "{e}");
    assert!(run(&["swap", &h, &cfg, "1", "5", "200000000", &min_out, &p, BLOCKHASH, "--allow-unknown-pools"]).is_err());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_sharp_deposit_is_one_holder_signature() {
    let l = legs();
    let h = Pubkey::new_unique();
    let hs = h.to_string();
    let cfg = config_b64();
    let v = run(&["deposit-sharp", &hs, &cfg, "1", "2500000", BLOCKHASH]).unwrap();
    let (ixs, signers, keys) = card_ixs(&v);
    assert_eq!(signers, 1);
    assert_eq!(keys[0], h);
    assert_eq!(ixs.len(), 1);
    assert_eq!(ixs[0].0, sharp_card::instruction::DepositSharp::DISCRIMINATOR.to_vec());
    assert_eq!(ixs[0].1, 2_500_000u64.to_le_bytes().to_vec());
    // The card's SHARP account, the holder's SHARP account and the SHARP mint are
    // named; no stock mint, no swap program.
    for k in [ata(&card(1), &l.mints[5], &TOKEN), ata(&h, &l.mints[5], &TOKEN), l.mints[5], ATA_PROGRAM] {
        assert!(keys.contains(&k), "{k}");
    }
    for k in l.mints[..5].iter().chain([&JUPITER, &TOKEN_2022]) {
        assert!(!keys.contains(k), "{k}");
    }
    // Another account of the holder's.
    let other = Pubkey::new_unique();
    let v = run(&["deposit-sharp", &hs, &cfg, "1", "1", BLOCKHASH, "--from", &other.to_string()]).unwrap();
    let (_, signers, keys) = card_ixs(&v);
    assert!(signers == 1 && keys.contains(&other) && !keys.contains(&ata(&h, &l.mints[5], &TOKEN)));
    // Zero is refused before anything is built.
    assert!(run(&["deposit-sharp", &hs, &cfg, "1", "0", BLOCKHASH]).unwrap_err().contains("over zero"));
}

fn b64_account<T: anchor_lang::AccountSerialize>(a: &T) -> String {
    let mut d = vec![];
    a.try_serialize(&mut d).unwrap();
    b64(&d)
}

#[test]
fn one_signature_pays_in_and_places_the_order() {
    let (h, b) = (Pubkey::new_unique(), Pubkey::new_unique());
    let (hs, bs, cfg) = (h.to_string(), b.to_string(), config_b64());
    let next = decode_config(&base64::engine::general_purpose::STANDARD.decode(&cfg).unwrap()).unwrap().next_number.to_string();
    let args = |n: &str, min5: &str, extra: &[&str]| -> Vec<String> {
        let mut v: Vec<String> = ["place-order", &hs, &cfg, n, &bs, "160", "161", "162", "163", "164", "200", "1", "2", "3", "4", "5", min5, "1800000000", "3000000", BLOCKHASH].iter().map(|s| s.to_string()).collect();
        v.extend(extra.iter().map(|s| s.to_string()));
        v
    };
    let go = |v: Vec<String>| run(&v.iter().map(|s| s.as_str()).collect::<Vec<_>>());
    let v = go(args(&next, "6", &["--create", "1000000000"])).unwrap();
    let (ixs, signers, keys) = card_ixs(&v);
    assert_eq!((ixs.len(), signers, keys[0]), (2, 1, h));
    assert_eq!(ixs[0].0, sharp_card::instruction::CreateCard::DISCRIMINATOR.to_vec());
    assert_eq!(ixs[1].0, sharp_card::instruction::PlaceOrder::DISCRIMINATOR.to_vec());
    let mut want = b.to_bytes().to_vec();
    for m in [160, 161, 162, 163, 164, 200, 1, 2, 3, 4, 5, 6u64] {
        want.extend(m.to_le_bytes());
    }
    want.extend(1_800_000_000i64.to_le_bytes());
    want.extend(3_000_000u64.to_le_bytes());
    assert_eq!(ixs[1].1, want);
    println!("create + place_order: {} bytes, {} accounts", v["bytes"], v["accounts"]);
    let v = go(args("1", "6", &["--top-up", "1000000000"])).unwrap();
    let (ixs, _, _) = card_ixs(&v);
    assert_eq!(ixs[0].0, sharp_card::instruction::TopUp::DISCRIMINATOR.to_vec());
    println!("top_up + place_order: {} bytes, {} accounts", v["bytes"], v["accounts"]);
    let v = go(args("1", "6", &[])).unwrap();
    assert_eq!(card_ixs(&v).0.len(), 1);
    println!("place_order: {} bytes, {} accounts", v["bytes"], v["accounts"]);
    // The wrong next number, a missing minimum, two pay-ins.
    assert!(go(args("999", "6", &["--create", "1000000000"])).unwrap_err().contains("next card"));
    assert!(go(args("1", "0", &["--top-up", "1000000000"])).unwrap_err().contains("over zero"));
    assert!(go(args(&next, "6", &["--create", "1", "--top-up", "1"])).unwrap_err().contains("not both"));
}

#[test]
fn the_buyer_fills_a_leg_of_the_order() {
    let mut l = legs();
    l.mints[5] = "96GQHCU6vBhgqzpv3ceYH1rdGMQFmJg6KwdSBimKgTWb".parse().unwrap();
    let cfg = config_for(&l);
    let (h, b) = (Pubkey::new_unique(), Pubkey::new_unique());
    let saved = format!("{}/tests/fixtures/route_sharp.json", env!("CARGO_MANIFEST_DIR"));
    let answer: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&saved).unwrap()).unwrap();
    let floor: u64 = answer["quote"]["otherAmountThreshold"].as_str().unwrap().parse().unwrap();
    let c = |pending: u64| {
        b64_account(&sharp_card::Card { number: 1, nft_mint: nft_mint(1), bump: 1, amounts: [0; 6], pending: [0, 0, 0, 0, 0, pending], spent: [0; 6], paid_in: 1, refunded: 0, created_at: 1 })
    };
    let o = |number: u64, lamports: u64, min: u64| {
        b64_account(&sharp_card::Order { card: card(number), holder: h, buyer: b, lamports: [0, 0, 0, 0, 0, lamports], min_out: [0, 0, 0, 0, 0, min], expires_at: 1_800_000_000, fee_per_leg: 3_000_000, bump: 1 })
    };
    let (bs, hs) = (b.to_string(), h.to_string());
    let v = run(&["fill", &bs, &cfg, &c(200_000_000), &o(1, 200_000_000, floor), "5", "3000000", &saved, BLOCKHASH]).unwrap();
    let (ixs, signers, keys) = card_ixs(&v);
    assert_eq!((ixs.len(), signers, keys[0]), (1, 1, b));
    assert_eq!(ixs[0].0, sharp_card::instruction::FillLeg::DISCRIMINATOR.to_vec());
    assert_eq!(ixs[0].1[..9], [&[5u8][..], &3_000_000u64.to_le_bytes()].concat());
    assert!(keys.contains(&order(1, &h)) && !keys.contains(&h));
    println!("fill, SHARP leg: {} bytes, {} accounts", v["bytes"], v["accounts"]);
    // An order for less than the route's own floor is still held to the floor, and passes.
    run(&["fill", &bs, &cfg, &c(200_000_000), &o(1, 200_000_000, 1), "5", "3000000", &saved, BLOCKHASH]).unwrap();
    // More than the route brings; another amount; another buyer, card or leg.
    let no = |a: &[&str], want: &str| {
        let e = run(a).unwrap_err();
        assert!(e.contains(want), "{e}");
    };
    no(&["fill", &bs, &cfg, &c(200_000_000), &o(1, 200_000_000, floor * 2), "5", "3000000", &saved, BLOCKHASH], "asks for at least");
    assert!(run(&["fill", &bs, &cfg, &c(100_000_000), &o(1, 200_000_000, floor), "5", "3000000", &saved, BLOCKHASH]).is_err());
    no(&["fill", &hs, &cfg, &c(200_000_000), &o(1, 200_000_000, floor), "5", "3000000", &saved, BLOCKHASH], "as its buyer");
    no(&["fill", &bs, &cfg, &c(200_000_000), &o(1, 200_000_000, floor), "5", "3000001", &saved, BLOCKHASH], "a leg, not");
    no(&["fill", &bs, &cfg, &c(200_000_000), &o(2, 200_000_000, floor), "5", "3000000", &saved, BLOCKHASH], "another card");
    no(&["fill", &bs, &cfg, &c(200_000_000), &o(1, 200_000_000, floor), "4", "3000000", &saved, BLOCKHASH], "nothing is left");
    no(&["fill", &bs, &cfg, &c(200_000_000), &o(1, 200_000_000, floor), "6", "3000000", &saved, BLOCKHASH], "0 to 5");
    let v = run(&["read-order", &o(1, 200_000_000, 9)]).unwrap();
    assert_eq!((v["buyer"].as_str().unwrap(), v["holder"].as_str().unwrap(), v["min_out"][5].as_u64()), (bs.as_str(), hs.as_str(), Some(9)));
    assert!(run(&["read-order", &c(1)]).is_err());

    // The clean-up commands: one signature each, the signer paying.
    let v = run(&["close-order", &bs, &hs, "1", BLOCKHASH]).unwrap();
    let (ixs, signers, keys) = card_ixs(&v);
    assert_eq!((signers, keys[0]), (1, b));
    assert!(keys.contains(&h));
    assert_eq!(ixs[0].0, sharp_card::instruction::CloseOrder::DISCRIMINATOR.to_vec());
    let v = run(&["tidy", &bs, &hs, "1", &l.mints[0].to_string(), &TOKEN_2022.to_string(), BLOCKHASH]).unwrap();
    let (ixs, _, keys) = card_ixs(&v);
    assert_eq!(ixs[0].0, sharp_card::instruction::Tidy::DISCRIMINATOR.to_vec());
    assert!(keys.contains(&ata(&card(1), &l.mints[0], &TOKEN_2022)));
}

#[test]
fn one_signature_places_a_sell_order() {
    let (h, b) = (Pubkey::new_unique(), Pubkey::new_unique());
    let (hs, bs, cfg) = (h.to_string(), b.to_string(), config_b64());
    let args = |tokens: [u64; 6], min: [u64; 6], held: [u64; 6], extra: &[&str]| {
        let mut v: Vec<String> = ["place-sell-order", &hs, &cfg, "1", &bs].iter().map(|s| s.to_string()).collect();
        v.extend([tokens, min, held].concat().iter().map(|n| n.to_string()));
        v.extend(["1800000000", "3000000", BLOCKHASH].iter().chain(extra).map(|s| s.to_string()));
        run(&v.iter().map(|s| s.as_str()).collect::<Vec<_>>())
    };
    let (tokens, min, held) = ([10, 0, 12, 13, 14, 15], [1, 0, 3, 4, 5, 6], [10, 11, 12, 13, 14, 99]);
    let v = args(tokens, min, held, &[]).unwrap();
    let (ixs, signers, keys) = card_ixs(&v);
    assert_eq!((ixs.len(), signers, keys[0]), (1, 1, h));
    assert_eq!(ixs[0].0, sharp_card::instruction::PlaceSellOrder::DISCRIMINATOR.to_vec());
    let mut want = b.to_bytes().to_vec();
    for n in [tokens, min, held].concat() {
        want.extend(n.to_le_bytes());
    }
    want.extend(1_800_000_000i64.to_le_bytes());
    want.extend(3_000_000u64.to_le_bytes());
    assert_eq!(ixs[0].1, want);
    assert!(keys.contains(&sell_order(1, &h)));
    println!("place_sell_order: {} bytes, {} accounts", v["bytes"], v["accounts"]);
    // The old one closed in front, still one signature.
    let v = args(tokens, min, held, &["--replace"]).unwrap();
    let (ixs, signers, _) = card_ixs(&v);
    assert_eq!((ixs.len(), signers), (2, 1));
    assert_eq!(ixs[0].0, sharp_card::instruction::CloseSellOrder::DISCRIMINATOR.to_vec());
    println!("close_sell_order + place_sell_order: {} bytes, {} accounts", v["bytes"], v["accounts"]);
    // No minimum, more than held, nothing at all.
    assert!(args(tokens, [1, 0, 0, 4, 5, 6], held, &[]).unwrap_err().contains("leg 2 is for sale"));
    assert!(args(tokens, min, [9, 11, 12, 13, 14, 99], &[]).unwrap_err().contains("only 9 held"));
    assert!(args([0; 6], min, held, &[]).unwrap_err().contains("nothing to sell"));
    let v = run(&["addresses", "1", &hs]).unwrap();
    assert_eq!(v["sell_order"].as_str().unwrap(), sell_order(1, &h).to_string());
}

#[test]
fn the_buyer_sells_a_leg_of_the_order() {
    let mut l = legs();
    l.mints[5] = "96GQHCU6vBhgqzpv3ceYH1rdGMQFmJg6KwdSBimKgTWb".parse().unwrap();
    let cfg = config_for(&l);
    let (h, b) = (Pubkey::new_unique(), Pubkey::new_unique());
    let saved = format!("{}/tests/fixtures/sell_sharp.json", env!("CARGO_MANIFEST_DIR"));
    let answer: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&saved).unwrap()).unwrap();
    let get = |f: &str| -> u64 { answer["quote"][f].as_str().unwrap().parse().unwrap() };
    let (amount, floor) = (get("inAmount"), get("otherAmountThreshold"));
    let c = |held: u64| {
        b64_account(&sharp_card::Card { number: 1, nft_mint: nft_mint(1), bump: 1, amounts: [0, 0, 0, 0, 0, held], pending: [0; 6], spent: [0; 6], paid_in: 1, refunded: 0, created_at: 1 })
    };
    let o = |number: u64, tokens: u64, min: u64| {
        b64_account(&sharp_card::SellOrder { card: card(number), holder: h, buyer: b, tokens: [0, 0, 0, 0, 0, tokens], min_sol: [0, 0, 0, 0, 0, min], expires_at: 1_800_000_000, fee_per_leg: 3_000_000, bump: 1 })
    };
    let (bs, hs) = (b.to_string(), h.to_string());
    let v = run(&["sell", &bs, &cfg, &c(amount), &o(1, amount, floor), "5", "3000000", &saved, BLOCKHASH]).unwrap();
    let (ixs, signers, keys) = card_ixs(&v);
    assert_eq!((ixs.len(), signers, keys[0]), (1, 1, b));
    assert_eq!(ixs[0].0, sharp_card::instruction::SellLeg::DISCRIMINATOR.to_vec());
    assert_eq!(ixs[0].1[..9], [&[5u8][..], &3_000_000u64.to_le_bytes()].concat());
    assert!(keys.contains(&sell_order(1, &h)) && keys.contains(&h) && !keys.contains(&order(1, &h)));
    println!("sell_leg, SHARP leg: {} bytes, {} accounts", v["bytes"], v["accounts"]);
    // The card holds more than is for sale; its copy of the balance is out of date.
    run(&["sell", &bs, &cfg, &c(amount * 2), &o(1, amount, 1), "5", "3000000", &saved, BLOCKHASH]).unwrap();
    run(&["sell", &bs, &cfg, &c(0), &o(1, amount, floor), "5", "3000000", &saved, BLOCKHASH, "--held", &amount.to_string()]).unwrap();
    let no = |a: &[&str], want: &str| {
        let e = run(a).unwrap_err();
        assert!(e.contains(want), "{e}");
    };
    no(&["sell", &bs, &cfg, &c(amount), &o(1, amount, floor * 2), "5", "3000000", &saved, BLOCKHASH], "asks for at least");
    // Less in the card than the route sells.
    no(&["sell", &bs, &cfg, &c(amount - 1), &o(1, amount, floor), "5", "3000000", &saved, BLOCKHASH], "built to spend");
    no(&["sell", &bs, &cfg, &c(0), &o(1, amount, floor), "5", "3000000", &saved, BLOCKHASH], "nothing is left");
    no(&["sell", &hs, &cfg, &c(amount), &o(1, amount, floor), "5", "3000000", &saved, BLOCKHASH], "as its buyer");
    no(&["sell", &bs, &cfg, &c(amount), &o(1, amount, floor), "5", "3000001", &saved, BLOCKHASH], "a leg, not");
    no(&["sell", &bs, &cfg, &c(amount), &o(2, amount, floor), "5", "3000000", &saved, BLOCKHASH], "another card");
    no(&["sell", &bs, &cfg, &c(amount), &o(1, amount, floor), "4", "3000000", &saved, BLOCKHASH], "nothing is left");
    no(&["sell", &bs, &cfg, &c(amount), &o(1, amount, floor), "6", "3000000", &saved, BLOCKHASH], "0 to 5");
    // The answer of a purchase.
    let purchase = format!("{}/tests/fixtures/route_sharp.json", env!("CARGO_MANIFEST_DIR"));
    no(&["sell", &bs, &cfg, &c(amount), &o(1, amount, floor), "5", "3000000", &purchase, BLOCKHASH], "sell from");
    let v = run(&["read-sell-order", &o(1, amount, 9)]).unwrap();
    assert_eq!((v["buyer"].as_str().unwrap(), v["holder"].as_str().unwrap()), (bs.as_str(), hs.as_str()));
    assert_eq!((v["tokens"][5].as_u64(), v["min_sol"][5].as_u64()), (Some(amount), Some(9)));
    assert!(run(&["read-sell-order", &c(1)]).is_err() && run(&["read-order", &o(1, 1, 1)]).is_err());
    let v = run(&["ask-sell", &cfg, "1", "5"]).unwrap();
    assert_eq!((v["inputMint"].as_str().unwrap(), v["outputMint"].as_str().unwrap()), (l.mints[5].to_string().as_str(), sharp_card::WSOL_MINT.to_string().as_str()));
    assert_eq!(v["destinationTokenAccount"].as_str().unwrap(), ata(&card(1), &sharp_card::WSOL_MINT, &TOKEN).to_string());

    let v = run(&["close-sell-order", &bs, &hs, "1", BLOCKHASH]).unwrap();
    let (ixs, signers, keys) = card_ixs(&v);
    assert_eq!((signers, keys[0]), (1, b));
    assert!(keys.contains(&h) && keys.contains(&sell_order(1, &h)));
    assert_eq!(ixs[0].0, sharp_card::instruction::CloseSellOrder::DISCRIMINATOR.to_vec());
    let v = run(&["tidy-sell", &bs, &hs, "1", &l.mints[0].to_string(), &TOKEN_2022.to_string(), BLOCKHASH]).unwrap();
    let (ixs, _, keys) = card_ixs(&v);
    assert_eq!(ixs[0].0, sharp_card::instruction::TidySell::DISCRIMINATOR.to_vec());
    assert!(keys.contains(&ata(&card(1), &l.mints[0], &TOKEN_2022)));
}
