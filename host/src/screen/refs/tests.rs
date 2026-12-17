//! NB-003 pass/fail #25 (unit proof only): `click` and `set_value` take a ref only when the current holder's latest
//! read of a surface emitted it on the current helper link. Guessed, older, evicted, foreign-holder and post-restart
//! refs fail closed with the one message that tells the model to read again.
//!
//! The driver session is the helper's to enforce: `Refs` learns of a new one only from a read, which then voids
//! every earlier ref, and until then names the session its refs were read in (`driver`) so the helper can refuse
//! them. That refusal is the Swift helper's and is not proven here.
use super::*;

const REFUSED: &str = "That ref_id isn't from your latest read of the window. Re-read the window first.";
const HOLDER: &str = "node:server-1:turn-1";
const GENERATION: &str = "base:1";
/// The driver session the helper named in a read's `nimbusDriver`.
const DRIVER: &str = "driver-1";
/// The one running process a menubar read was bound to (`nimbusTarget.pid`).
const PID: i32 = 4242;

fn quit(pid: i32) -> Menu {
    Menu::Quit { app: "TextEdit".into(), pid }
}

/// The plan's cap (Decided 24: at most 16 surfaces per holder), written out so a changed constant fails here.
const PLAN_SURFACES: usize = 16;

fn window(ids: &[&str]) -> HashMap<String, Option<Menu>> {
    ids.iter().map(|id| ((*id).to_owned(), None)).collect()
}

fn refused(refs: &Refs, holder: &str, generation: &str, ref_id: &str) {
    let error = refs.check(holder, generation, ref_id).expect_err(ref_id).to_string();
    assert_eq!(error, REFUSED, "{holder} {generation} {ref_id}");
}

fn accepted(refs: &Refs, holder: &str, generation: &str, ref_id: &str) -> Option<Menu> {
    refs.check(holder, generation, ref_id).unwrap_or_else(|e| panic!("{ref_id} refused: {e:#}"))
}

#[test]
fn nothing_is_accepted_before_the_first_read() {
    let refs = Refs::default();
    for ref_id in ["@s1:e1", "@s1zqvtjk9yzbsv:e90", "", "e1"] {
        refused(&refs, HOLDER, GENERATION, ref_id);
        refused(&refs, "", "", ref_id);
    }
    assert_eq!(refs.driver(), None, "no read, no driver session to send a ref to");
}

#[test]
fn a_ref_the_latest_read_emitted_is_accepted_and_a_guessed_one_is_refused() {
    let mut refs = Refs::default();
    refs.remember(HOLDER, GENERATION, DRIVER, "window:TextEdit:w-1".into(), window(&["@s1:e1", "@s1:e2"]));
    assert_eq!(accepted(&refs, HOLDER, GENERATION, "@s1:e1"), None);
    assert_eq!(accepted(&refs, HOLDER, GENERATION, "@s1:e2"), None);
    for guessed in ["@s1:e3", "@s1:e", "@s1:e11", "@s1:e1 ", " @s1:e1", "@S1:E1", "@s2:e1", "@s1:e1:e2", "e1", ""] {
        refused(&refs, HOLDER, GENERATION, guessed);
    }
}

#[test]
fn a_second_read_of_a_surface_voids_the_refs_of_its_first_read() {
    let mut refs = Refs::default();
    refs.remember(HOLDER, GENERATION, DRIVER, "window:TextEdit:w-1".into(), window(&["@s1:e1", "@s1:e2"]));
    refs.remember(HOLDER, GENERATION, DRIVER, "window:TextEdit:w-1".into(), window(&["@s2:e1"]));
    refused(&refs, HOLDER, GENERATION, "@s1:e1");
    refused(&refs, HOLDER, GENERATION, "@s1:e2");
    assert_eq!(accepted(&refs, HOLDER, GENERATION, "@s2:e1"), None);
    // A read that emitted nothing leaves nothing to press on that surface.
    refs.remember(HOLDER, GENERATION, DRIVER, "window:TextEdit:w-1".into(), HashMap::new());
    refused(&refs, HOLDER, GENERATION, "@s2:e1");
}

#[test]
fn ten_reads_of_one_surface_leave_only_the_tenth_usable() {
    let mut refs = Refs::default();
    for read in 1..=10 {
        refs.remember(HOLDER, GENERATION, DRIVER, "menubar:TextEdit".into(), window(&[&format!("@s{read}:e90")]));
    }
    for older in 1..=9 {
        refused(&refs, HOLDER, GENERATION, &format!("@s{older}:e90"));
    }
    assert_eq!(accepted(&refs, HOLDER, GENERATION, "@s10:e90"), None);
}

#[test]
fn the_oldest_surface_is_forgotten_past_the_cap_and_its_refs_fail_closed() {
    let mut refs = Refs::default();
    let read = |refs: &mut Refs, n: usize| {
        refs.remember(HOLDER, GENERATION, DRIVER, format!("window:App:w-{n}"), window(&[&format!("@s{n}:e1")]));
    };
    // More than nine reads of different surfaces: every one of them is still its holder's latest read.
    for n in 1..=10 {
        read(&mut refs, n);
    }
    for n in 1..=10 {
        assert_eq!(accepted(&refs, HOLDER, GENERATION, &format!("@s{n}:e1")), None, "surface {n}");
    }
    for n in 11..=PLAN_SURFACES {
        read(&mut refs, n);
    }
    assert_eq!(accepted(&refs, HOLDER, GENERATION, "@s1:e1"), None, "the cap itself still holds the first");
    read(&mut refs, PLAN_SURFACES + 1);
    refused(&refs, HOLDER, GENERATION, "@s1:e1");
    for n in 2..=PLAN_SURFACES + 1 {
        assert_eq!(accepted(&refs, HOLDER, GENERATION, &format!("@s{n}:e1")), None, "surface {n}");
    }
    // Far past the cap, never more than the cap stays usable and an evicted ref never comes back.
    for n in PLAN_SURFACES + 2..=100 {
        read(&mut refs, n);
    }
    let usable = (1..=100).filter(|n| refs.check(HOLDER, GENERATION, &format!("@s{n}:e1")).is_ok()).count();
    assert_eq!(usable, PLAN_SURFACES);
    for n in 1..=100 - PLAN_SURFACES {
        refused(&refs, HOLDER, GENERATION, &format!("@s{n}:e1"));
    }
}

#[test]
fn reading_a_surface_again_keeps_it_from_being_the_oldest() {
    let mut refs = Refs::default();
    for n in 1..=PLAN_SURFACES {
        refs.remember(HOLDER, GENERATION, DRIVER, format!("window:App:w-{n}"), window(&[&format!("@s{n}:e1")]));
    }
    refs.remember(HOLDER, GENERATION, DRIVER, "window:App:w-1".into(), window(&["@s1b:e1"]));
    refs.remember(HOLDER, GENERATION, DRIVER, "window:App:w-new".into(), window(&["@snew:e1"]));
    assert_eq!(accepted(&refs, HOLDER, GENERATION, "@s1b:e1"), None, "the surface read again stays");
    refused(&refs, HOLDER, GENERATION, "@s1:e1");
    refused(&refs, HOLDER, GENERATION, "@s2:e1");
}

#[test]
fn another_holder_never_uses_a_holders_refs() {
    let mut refs = Refs::default();
    refs.remember(HOLDER, GENERATION, DRIVER, "window:TextEdit:w-1".into(), window(&["@s1:e1"]));
    for foreign in
        ["node:server-1:turn-2", "node:server-2:turn-1", "node:server-1:turn-10", "mika", "", "NODE:SERVER-1:TURN-1"]
    {
        refused(&refs, foreign, GENERATION, "@s1:e1");
    }
    assert_eq!(accepted(&refs, HOLDER, GENERATION, "@s1:e1"), None, "a refused foreign check changes nothing");
    // Once another holder reads, the first holder's refs are gone for both of them.
    refs.remember("mika", GENERATION, DRIVER, "window:Notes:w-9".into(), window(&["@s7:e1"]));
    refused(&refs, HOLDER, GENERATION, "@s1:e1");
    refused(&refs, "mika", GENERATION, "@s1:e1");
    refused(&refs, HOLDER, GENERATION, "@s7:e1");
    assert_eq!(accepted(&refs, "mika", GENERATION, "@s7:e1"), None);
}

#[test]
fn a_new_helper_link_or_a_restart_voids_every_ref() {
    let mut refs = Refs::default();
    refs.remember(HOLDER, "base:1", DRIVER, "window:TextEdit:w-1".into(), window(&["@s1:e1"]));
    refs.remember(
        HOLDER,
        "base:1",
        DRIVER,
        "menubar:TextEdit".into(),
        HashMap::from([("@s2:e93".to_owned(), Some(Menu::New))]),
    );
    // The same holder on a new link (`base:2`), or after the host restarted (`other:1`).
    for stale in ["base:2", "other:1", "base:11", "base:", ""] {
        refused(&refs, HOLDER, stale, "@s1:e1");
        refused(&refs, HOLDER, stale, "@s2:e93");
    }
    // Its first read on the new link forgets everything read on the old one, under either generation.
    refs.remember(HOLDER, "base:2", DRIVER, "window:TextEdit:w-1".into(), window(&["@s3:e1"]));
    for generation in ["base:1", "base:2"] {
        refused(&refs, HOLDER, generation, "@s1:e1");
        refused(&refs, HOLDER, generation, "@s2:e93");
    }
    refused(&refs, HOLDER, "base:1", "@s3:e1");
    assert_eq!(accepted(&refs, HOLDER, "base:2", "@s3:e1"), None);
}

/// The driver restarted under the same holder and helper link: the first read its new session serves voids every
/// ref the old one emitted, menu refs included, and a ref action is addressed only to the session that read it.
#[test]
fn a_read_in_another_driver_session_voids_every_ref_of_the_one_before() {
    let mut refs = Refs::default();
    let menubar = HashMap::from([("@s1:e90".to_owned(), Some(quit(PID))), ("@s1:e93".to_owned(), Some(Menu::New))]);
    refs.remember(HOLDER, GENERATION, DRIVER, "menubar:TextEdit".into(), menubar);
    refs.remember(HOLDER, GENERATION, DRIVER, "window:TextEdit:w-1".into(), window(&["@s2:e4"]));
    assert_eq!(refs.driver(), Some(DRIVER));
    // Until a read says otherwise the refs stay addressed to the session that read them, never to a newer one.
    assert_eq!(accepted(&refs, HOLDER, GENERATION, "@s1:e90"), Some(quit(PID)));
    assert_eq!(refs.driver(), Some(DRIVER), "a check never moves refs to another session");

    // One read of an unrelated surface in the restarted driver's session.
    refs.remember(HOLDER, GENERATION, "driver-2", "window:TextEdit:w-2".into(), window(&["@s3:e1"]));
    assert_eq!(refs.driver(), Some("driver-2"));
    for stale in ["@s1:e90", "@s1:e93", "@s2:e4"] {
        refused(&refs, HOLDER, GENERATION, stale);
    }
    assert_eq!(accepted(&refs, HOLDER, GENERATION, "@s3:e1"), None);

    // The menubar read again there: its refs are that read's, and Quit is bound to the process that read found.
    let menubar = HashMap::from([("@s4:e90".to_owned(), Some(quit(PID + 1))), ("@s4:e93".to_owned(), Some(Menu::New))]);
    refs.remember(HOLDER, GENERATION, "driver-2", "menubar:TextEdit".into(), menubar);
    assert_eq!(accepted(&refs, HOLDER, GENERATION, "@s4:e90"), Some(quit(PID + 1)));
    assert_eq!(accepted(&refs, HOLDER, GENERATION, "@s3:e1"), None, "one session: both surfaces stay");
    for stale in ["@s1:e90", "@s1:e93", "@s2:e4"] {
        refused(&refs, HOLDER, GENERATION, stale);
    }
    // The old session's name coming back is another session still: nothing of the newer one survives it.
    refs.remember(HOLDER, GENERATION, DRIVER, "window:TextEdit:w-1".into(), window(&["@s5:e1"]));
    refused(&refs, HOLDER, GENERATION, "@s4:e90");
    refused(&refs, HOLDER, GENERATION, "@s3:e1");
    refused(&refs, HOLDER, GENERATION, "@s1:e90");
    assert_eq!(refs.driver(), Some(DRIVER));
}

#[test]
fn a_holder_that_ended_keeps_nothing_and_anothers_end_changes_nothing() {
    let mut refs = Refs::default();
    refs.remember(HOLDER, GENERATION, DRIVER, "window:TextEdit:w-1".into(), window(&["@s1:e1"]));
    refs.end("node:server-1:turn-2");
    refs.end("");
    assert_eq!(accepted(&refs, HOLDER, GENERATION, "@s1:e1"), None, "another holder's end isn't this one's");
    assert_eq!(refs.driver(), Some(DRIVER));
    refs.end(HOLDER);
    refused(&refs, HOLDER, GENERATION, "@s1:e1");
    assert_eq!(refs.driver(), None, "an ended holder leaves no driver session to send a ref to");
    refs.end(HOLDER);
    refused(&refs, HOLDER, GENERATION, "@s1:e1");
    // The same holder name reading again starts from nothing.
    refs.remember(HOLDER, GENERATION, DRIVER, "window:TextEdit:w-1".into(), window(&["@s2:e1"]));
    refused(&refs, HOLDER, GENERATION, "@s1:e1");
    assert_eq!(accepted(&refs, HOLDER, GENERATION, "@s2:e1"), None);
}

#[test]
fn a_menubar_ref_says_what_it_presses_and_a_window_ref_never_does() {
    let mut refs = Refs::default();
    let menubar = HashMap::from([("@s1:e90".to_owned(), Some(quit(PID))), ("@s1:e93".to_owned(), Some(Menu::New))]);
    refs.remember(HOLDER, GENERATION, DRIVER, "menubar:TextEdit".into(), menubar);
    refs.remember(HOLDER, GENERATION, DRIVER, "window:TextEdit:w-1".into(), window(&["@s2:e4"]));
    // Quit says the app and the one process its read was bound to, exactly as read.
    let read = Some(Menu::Quit { app: "TextEdit".into(), pid: PID });
    assert_eq!(accepted(&refs, HOLDER, GENERATION, "@s1:e90"), read);
    assert_eq!(accepted(&refs, HOLDER, GENERATION, "@s1:e93"), Some(Menu::New));
    assert_eq!(accepted(&refs, HOLDER, GENERATION, "@s2:e4"), None);
    // The rest of that menubar snapshot (the Apple menu's e1..e69, Quit and Keep Windows e91, Open… e94) was never
    // emitted, so it is as unknown as a guess.
    for forbidden in ["@s1:e1", "@s1:e2", "@s1:e57", "@s1:e60", "@s1:e64", "@s1:e68", "@s1:e91", "@s1:e94"] {
        refused(&refs, HOLDER, GENERATION, forbidden);
    }
    // A later menubar read without those items takes them away again.
    refs.remember(HOLDER, GENERATION, DRIVER, "menubar:TextEdit".into(), HashMap::new());
    refused(&refs, HOLDER, GENERATION, "@s1:e90");
    refused(&refs, HOLDER, GENERATION, "@s1:e93");
    assert_eq!(accepted(&refs, HOLDER, GENERATION, "@s2:e4"), None);
}
