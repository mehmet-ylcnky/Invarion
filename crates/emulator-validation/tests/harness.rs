//! Spec 01 task D2: the emulator process harness starts, answers its health
//! route, and stops cleanly when dropped (R8.1).

use emulator_validation::{Emulator, is_healthy};

#[test]
fn started_emulator_is_healthy_and_stops_cleanly() {
    let emu = Emulator::start().expect("start the emulator");
    let ca = emu.ca.clone().expect("a started emulator has a CA");
    assert!(ca.exists(), "{} missing while running", ca.display());
    assert!(is_healthy(&emu.endpoint, Some(&ca)), "{}/__admin/health is not ok", emu.endpoint);
    let endpoint = emu.endpoint.clone();

    drop(emu);
    assert!(!is_healthy(&endpoint, Some(&ca)), "{endpoint} still answers after drop");
    // A clean (SIGTERM) stop deletes the per-run files; SIGKILL would leave them.
    assert!(!ca.exists(), "{} left behind: the emulator was not stopped cleanly", ca.display());
}
