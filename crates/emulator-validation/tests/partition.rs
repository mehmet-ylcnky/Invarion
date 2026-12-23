//! Spec 02 Phase D: keyed settlement on the DynamoDB ledger (D1).
//! Run: cargo test -p emulator-validation --test partition

use emulator_validation::ledger::{Balance, Ledgers, Released, Reservation, Settled, res_key, tomb_key};
use emulator_validation::{Checks, Emulator, sdk_config, setup};
use std::process::ExitCode;

type R = Result<String, String>;

fn main() -> ExitCode {
    let (emu, rt) = match setup() {
        Ok(x) => x,
        Err(e) => {
            println!("FAIL setup: {e}");
            return ExitCode::FAILURE;
        }
    };
    println!("emulator at {}, table {}", emu.endpoint, emu.table());
    let checks = rt.block_on(d1(&emu));
    drop(emu);
    checks.exit_code("partition")
}

fn want(got: Balance, (avail, reserved, spent): (i64, i64, i64), what: &str) -> R {
    let want = Balance { avail, reserved, spent };
    if got == want { Ok(format!("{what} {got:?}")) } else { Err(format!("{what} {got:?}, expected {want:?}")) }
}

fn is<T: PartialEq + std::fmt::Debug>(got: T, expected: T, what: &str) -> Result<(), String> {
    if got == expected { Ok(()) } else { Err(format!("{what}: {got:?}, expected {expected:?}")) }
}

async fn d1(emu: &Emulator) -> Checks {
    let mut c = Checks::default();
    let client = aws_sdk_dynamodb::Client::new(&sdk_config(emu).await);
    let l = match Ledgers::create(client, &emu.table()).await {
        Ok(l) => l,
        Err(e) => {
            c.check("D1 create table", Err(e));
            return c;
        }
    };
    c.check("D1 open root 1000", l.open("root", 1_000).await.map(|()| "ok".into()));

    c.check("D1 reserve, settle, and a second settle applies nothing", async {
        is(l.reserve_keyed("root", "a", 100).await?, Reservation::Admitted, "reserve a")?;
        is(l.exists(&res_key("a")).await?, true, "res#a after reserve")?;
        is(l.settle_keyed("root", "a", 100, 60).await?, Settled::Applied, "first settle")?;
        is(l.settle_keyed("root", "a", 100, 60).await?, Settled::AlreadyApplied, "second settle")?;
        is(l.exists(&res_key("a")).await?, false, "res#a after settle")?;
        want(l.balance("root").await?, (940, 0, 60), "root")
    }.await);

    c.check("D1 reserve, release, and a second release applies nothing", async {
        is(l.reserve_keyed("root", "b", 50).await?, Reservation::Admitted, "reserve b")?;
        is(l.release_keyed("root", "b", 50).await?, Released::Released, "first release")?;
        is(l.release_keyed("root", "b", 50).await?, Released::Tombstoned, "second release")?;
        want(l.balance("root").await?, (940, 0, 60), "root")
    }.await);

    c.check("D1 release before reserve tombstones the id; the later reserve is denied", async {
        is(l.release_keyed("root", "c", 70).await?, Released::Tombstoned, "release c")?;
        is(l.exists(&tomb_key("c")).await?, true, "tomb#c")?;
        is(l.reserve_keyed("root", "c", 70).await?, Reservation::Denied, "reserve c")?;
        is(l.exists(&res_key("c")).await?, false, "res#c")?;
        want(l.balance("root").await?, (940, 0, 60), "root")
    }.await);

    c.check("D1 reserve above avail is denied and writes no reservation", async {
        is(l.reserve_keyed("root", "d", 10_000).await?, Reservation::Denied, "reserve d")?;
        is(l.exists(&res_key("d")).await?, false, "res#d")?;
        want(l.balance("root").await?, (940, 0, 60), "root")
    }.await);

    c.check("D1 reusing an open id is refused", async {
        is(l.reserve_keyed("root", "e", 10).await?, Reservation::Admitted, "reserve e")?;
        let again = l.reserve_keyed("root", "e", 10).await;
        is(l.release_keyed("root", "e", 10).await?, Released::Released, "release e")?;
        match again {
            Err(e) => Ok(format!("refused: {e}")),
            Ok(r) => Err(format!("second reserve of an open id returned {r:?}")),
        }
    }.await);

    // A delayed request and its release, sent at the same time: whichever lands first, the
    // money ends up free and no reservation is left open.
    c.check("D1 racing reserve and release leave nothing reserved", async {
        let ids: Vec<String> = (0..20).map(|i| format!("race-{i}")).collect();
        let races: Vec<_> = ids
            .iter()
            .enumerate()
            .map(|(i, id)| {
                let (l, id) = (l.clone(), id.clone());
                // Even ids send the reserve first, odd ids the release.
                tokio::spawn(async move {
                    if i % 2 == 0 {
                        tokio::join!(l.reserve_keyed("root", &id, 5), l.release_keyed("root", &id, 5))
                    } else {
                        let (release, reserve) = tokio::join!(l.release_keyed("root", &id, 5), l.reserve_keyed("root", &id, 5));
                        (reserve, release)
                    }
                })
            })
            .collect();
        let mut admitted = 0;
        for race in races {
            let (reserve, release) = race.await.map_err(|e| e.to_string())?;
            if reserve? == Reservation::Admitted {
                admitted += 1;
                is(release?, Released::Released, "release after an admitted reserve")?;
            } else {
                is(release?, Released::Tombstoned, "release before the reserve")?;
            }
        }
        for id in &ids {
            is(l.exists(&res_key(id)).await?, false, id)?;
        }
        want(l.balance("root").await?, (940, 0, 60), "root").map(|s| format!("{s}; {admitted} of 20 reserves admitted and released, the rest denied by a tombstone"))
    }.await);

    c.check("D1 reservation and tombstone items are not ledgers", async {
        let all = l.all().await?;
        let names: Vec<&str> = all.iter().map(|(pk, _)| pk.as_str()).collect();
        is(names, vec!["root"], "ledgers")?;
        R::Ok("all() returns only root".into())
    }.await);
    c
}
