//! Spec 01 tasks D3 (ledger operations) and, later, D5 (Central and Hierarchical
//! under concurrent workers). Run: cargo test -p emulator-validation --test ledger

use emulator_validation::ledger::{Balance, Ledgers, Reservation, TopUp};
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
    let checks = rt.block_on(run(&emu));
    drop(emu);
    checks.exit_code("ledger")
}

fn expect(got: Balance, want: (i64, i64, i64), what: &str) -> R {
    let want = Balance { avail: want.0, reserved: want.1, spent: want.2 };
    if got == want { Ok(format!("{what} {got:?}")) } else { Err(format!("{what} {got:?}, expected {want:?}")) }
}

async fn run(emu: &Emulator) -> Checks {
    let mut c = Checks::default();
    let client = aws_sdk_dynamodb::Client::new(&sdk_config(emu).await);
    let l = match Ledgers::create(client, &emu.table()).await {
        Ok(l) => l,
        Err(e) => {
            c.check("D3 create table", Err(e));
            return c;
        }
    };
    let token = |name: &str| format!("ledger-{}-{name}", emu.run_id);

    c.check("D3 open root 100 and child 0", async {
        l.open("root", 100).await?;
        l.open("child", 0).await?;
        R::Ok("2 ledgers".into())
    }.await);

    c.check("D3 open an existing ledger is refused", match l.open("root", 5).await {
        Ok(()) => Err("second open succeeded".into()),
        Err(e) => Ok(format!("refused: {e}")),
    });

    c.check("D3 invalid inputs are refused before any write", async {
        let refused = [
            l.reserve("root", 0).await.is_err(),
            l.settle("root", 10, 11).await.is_err(),
            l.settle("root", 10, -1).await.is_err(),
            l.top_up("root", "root", 5, &token("self")).await.is_err(),
            l.top_up("root", "child", 0, &token("zero")).await.is_err(),
        ];
        let b = l.balance("root").await?;
        if refused.iter().all(|x| *x) && b == (Balance { avail: 100, reserved: 0, spent: 0 }) {
            R::Ok(format!("all 5 refused, root {b:?}"))
        } else {
            R::Err(format!("refused {refused:?}, root {b:?}"))
        }
    }.await);

    c.check("D3 reserve 60: admitted", async {
        match l.reserve("root", 60).await? {
            Reservation::Admitted => expect(l.balance("root").await?, (40, 60, 0), "root"),
            Reservation::Denied => R::Err("denied".into()),
        }
    }.await);

    c.check("D3 reserve 60 again: denied, unchanged", async {
        match l.reserve("root", 60).await? {
            Reservation::Denied => expect(l.balance("root").await?, (40, 60, 0), "root"),
            Reservation::Admitted => R::Err("admitted with avail 40".into()),
        }
    }.await);

    c.check("D3 settle w 60 at a 45", async {
        l.settle("root", 60, 45).await?;
        expect(l.balance("root").await?, (55, 0, 45), "root")
    }.await);

    c.check("D3 settle more than reserved is refused", async {
        match l.settle("root", 10, 5).await {
            Ok(()) => R::Err("settled with reserved = 0".into()),
            Err(_) => expect(l.balance("root").await?, (55, 0, 45), "root unchanged"),
        }
    }.await);

    c.check("D3 reserve 20 then release", async {
        if l.reserve("root", 20).await? != Reservation::Admitted {
            return R::Err("reserve denied".into());
        }
        l.release("root", 20).await?;
        expect(l.balance("root").await?, (55, 0, 45), "root")
    }.await);

    c.check("D3 top-up 30, same token twice: applied once", async {
        let t = token("topup-1");
        if l.top_up("root", "child", 30, &t).await? != TopUp::Granted {
            return R::Err("first top-up not granted".into());
        }
        let again = l.top_up("root", "child", 30, &t).await?;
        let (r, ch) = (l.balance("root").await?, l.balance("child").await?);
        if again == TopUp::Granted && r.avail == 25 && ch.avail == 30 {
            R::Ok(format!("root {r:?}, child {ch:?}"))
        } else {
            R::Err(format!("replay {again:?}, root {r:?}, child {ch:?}"))
        }
    }.await);

    c.check("D3 top-up larger than the source: SourceShort, unchanged", async {
        let out = l.top_up("root", "child", 26, &token("topup-2")).await?;
        let (r, ch) = (l.balance("root").await?, l.balance("child").await?);
        if out == TopUp::SourceShort && r.avail == 25 && ch.avail == 30 {
            R::Ok(format!("{out:?}"))
        } else {
            R::Err(format!("{out:?}, root {r:?}, child {ch:?}"))
        }
    }.await);

    c.check("D3 top-up to a missing ledger: error, unchanged", async {
        match l.top_up("root", "nobody", 5, &token("topup-3")).await {
            Ok(out) => R::Err(format!("returned {out:?}")),
            Err(e) => {
                let r = l.balance("root").await?;
                if r.avail == 25 { R::Ok(format!("error: {e}")) } else { R::Err(format!("root changed to {r:?}")) }
            }
        }
    }.await);

    c.check("D3 conservation over all ledgers", async {
        let all = l.all().await?;
        let total: i64 = all.iter().map(|(_, b)| b.total()).sum();
        let ok = all.len() == 2 && total == 100 && all.iter().all(|(_, b)| b.avail >= 0 && b.reserved >= 0);
        if ok { R::Ok(format!("{all:?}, total {total}")) } else { R::Err(format!("{all:?}, total {total}")) }
    }.await);
    c
}
