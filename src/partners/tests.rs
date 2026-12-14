//! Seam: the agent-partner protocol over the Bevy-free rules session, for shared
//! decisions (#208). A partner sends JSON requests as it would over the socket;
//! the human acts through [`Host::human`], as the table's controls do. Setup edits
//! only place selected cards, clues and investigators where a witness needs them.
//! Expectations come from ticket #208, the play contract's "Shared decisions", and
//! the rules: Rules Reference p.26 ST.2 (each other investigator at the tester's
//! location may commit one card), p.7 "Clues" (any or all investigators contribute
//! to a group payment), p.3 "Triggered Abilities" and p.22 (a [fast] ability in
//! any player window), and FAQ 2.5 "Signature Cards".

use super::*;
use crate::gathering::Investigator::{Jacqueline, Patrice, Tony};
use std::collections::BTreeMap;

mod opportunities;

/// The rules session as a table, settled whenever the test says so; it records
/// whom each commit was attributed to.
struct Rules {
    session: Session,
    settled: bool,
    attributed: Vec<(String, Investigator)>,
}

impl Table for Rules {
    fn session(&self) -> &Session {
        &self.session
    }

    fn settled(&self) -> bool {
        self.settled
    }

    fn commit(&mut self, revision: u64, id: &str, by: Investigator) -> Result<(), String> {
        self.session
            .choose(revision, id)
            .map_err(|error| error.to_string())?;
        self.attributed.push((id.to_owned(), by));
        Ok(())
    }
}

struct Sitting {
    host: Host<u32>,
    rules: Rules,
    now: Instant,
    next: u32,
    answers: BTreeMap<u32, Value>,
}

impl Sitting {
    fn new(session: Session, partners: &[Investigator]) -> Self {
        let mut host = Host::new();
        for who in partners {
            assert!(host.set_selected(*who, true).is_empty());
        }
        assert!(host.set_enabled(true).is_empty());
        Self {
            host,
            rules: Rules {
                session,
                settled: true,
                attributed: Vec::new(),
            },
            now: Instant::now(),
            next: 0,
            answers: BTreeMap::new(),
        }
    }

    fn send(&mut self, request: &Value) -> u32 {
        self.next += 1;
        let ticket = self.next;
        let answers = self.host.receive(
            &request.to_string(),
            ticket,
            &mut self.rules,
            |_| false,
            self.now,
        );
        self.answers.extend(answers);
        ticket
    }

    fn ask(&mut self, request: Value) -> Value {
        let ticket = self.send(&request);
        self.take(ticket)
            .unwrap_or_else(|| panic!("{request} is held, not answered"))
    }

    /// Hand `who` to partners, or take it back.
    fn hand(&mut self, who: Investigator, to_partners: bool) {
        let answers = self.host.set_selected(who, to_partners);
        self.answers.extend(answers);
    }

    fn take(&mut self, ticket: u32) -> Option<Value> {
        self.answers.remove(&ticket)
    }

    fn poll(&mut self) {
        let answers = self.host.poll(&mut self.rules, |_| false, self.now);
        self.answers.extend(answers);
    }

    /// One partner session playing `investigator`.
    fn join(&mut self, investigator: &str) -> String {
        let answer = self.ask(json!({"op": "join", "investigators": [investigator]}));
        assert_eq!(answer["status"], "joined", "{answer}");
        answer["partner"].as_str().unwrap().to_owned()
    }

    /// The human's click, as the table's controls make it.
    fn human_try(&mut self, id: &str) -> Result<HumanChoice, String> {
        let session = &self.rules.session;
        assert!(
            self.host.control().human_may(session, id),
            "{id} is not the human's"
        );
        let revision = session.revision();
        let choice = self.host.human(session, revision, id)?;
        if choice == HumanChoice::Commit {
            self.rules
                .session
                .choose(revision, id)
                .map_err(|error| error.to_string())?;
        }
        self.poll();
        Ok(choice)
    }

    fn human(&mut self, id: &str) -> HumanChoice {
        self.human_try(id)
            .unwrap_or_else(|error| panic!("{id}: {error}"))
    }

    fn revision(&self) -> u64 {
        self.rules.session.revision()
    }

    fn offered(&self) -> Vec<String> {
        self.rules
            .session
            .observe()
            .choices
            .into_iter()
            .map(|choice| choice.id)
            .collect()
    }

    fn choose(&mut self, partner: &str, id: &str) -> Value {
        let revision = self.revision();
        self.ask(json!({"op": "choose", "partner": partner, "revision": revision, "id": id}))
    }

    fn ready(&mut self, partner: &str) -> Value {
        let revision = self.revision();
        self.ask(json!({"op": "ready", "partner": partner, "revision": revision}))
    }

    fn wait(&mut self, partner: &str) -> u32 {
        self.send(&json!({"op": "wait", "partner": partner, "timeout_seconds": 60}))
    }

    /// The pending shared decision of this kind, as the table shows it.
    fn shared(&self, kind: fn(&SharedKind) -> bool) -> SharedState {
        self.host
            .shared(&self.rules.session)
            .into_iter()
            .find(|state| kind(&state.kind))
            .unwrap_or_else(|| panic!("No such shared decision: {:?}", self.offered()))
    }
}

fn commitment(kind: &SharedKind) -> bool {
    *kind == SharedKind::Commitment
}

fn payment(kind: &SharedKind) -> bool {
    matches!(kind, SharedKind::Payment { .. })
}

fn window(kind: &SharedKind) -> bool {
    *kind == SharedKind::Window
}

fn option_ids(view: &Value) -> Vec<String> {
    view["decision"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|option| option["id"].as_str().unwrap().to_owned())
        .collect()
}

fn choose(session: &mut Session, id: &str) {
    session
        .choose(session.observe().revision, id)
        .unwrap_or_else(|error| panic!("{id}: {error}"));
}

/// The first turn of `of`, after a lead of Jacqueline and three kept hands. Every
/// investigator starts in the Study (The Gathering's setup).
fn turn(of: Investigator) -> Session {
    let mut session = Session::with_seed(89);
    for id in [
        "lead:jacqueline",
        "confirm-mulligan",
        "confirm-mulligan",
        "confirm-mulligan",
    ] {
        choose(&mut session, id);
    }
    choose(&mut session, &format!("turn:{}", of.id()));
    session
}

/// Tony investigates the Study with Unexpected Courage in his hand (two wild
/// icons, 01093) and Patrice's Violin in hers (one wild icon, 06016): each fits
/// any test. Jacqueline holds no card, so she takes no part. Returns the session
/// at the commitment window and the two cards.
fn tonys_commitment_window() -> (Session, u16, u16) {
    let mut session = turn(Tony);
    session.empty_hand_for_test(Jacqueline);
    let tonys = session.hand_for_test(Tony, "01093");
    let patrices = session.hand_for_test(Patrice, "06016");
    choose(&mut session, "action:ordinary:investigate");
    while session
        .observe()
        .choices
        .iter()
        .any(|choice| choice.id == "window:pass")
    {
        choose(&mut session, "window:pass");
    }
    (session, tonys, patrices)
}

/// Ticket #208, Commitments with two players: the window opens to both players at
/// once; each sets only its own investigators' cards (RR p.26 ST.2); each sees the
/// other's pending card; a change by either clears the other's readiness and wakes
/// it with a shared-decision event; the test goes ahead only when both are ready
/// on the same cards, and the decision names whose readiness is outstanding.
#[test]
fn a_commitment_shared_by_two_players_goes_ahead_only_when_both_are_ready_on_the_same_cards() {
    let (session, tonys, patrices) = tonys_commitment_window();
    let mut sitting = Sitting::new(session, &[Patrice]);
    let partner = sitting.join("patrice");
    let opened = sitting.ask(json!({"op": "wait", "partner": partner}));
    assert_eq!(
        opened["status"], "decision",
        "Opened to her at once: {opened}"
    );
    assert_eq!(opened["view"]["decision"]["yours"], true);
    let ids = option_ids(&opened["view"]);
    assert!(ids.contains(&format!("commit:{patrices}")), "{ids:?}");
    assert!(
        !ids.contains(&format!("commit:{tonys}")),
        "Only her own cards: {ids:?}"
    );
    assert!(ids.contains(&"commit:confirm".to_owned()), "{ids:?}");
    let human = sitting.host.control();
    assert!(!human.human_may(&sitting.rules.session, &format!("commit:{patrices}")));

    // The human's pending card is visible to the partner: her next wait answers
    // with the change.
    assert_eq!(
        sitting.human(&format!("commit:{tonys}")),
        HumanChoice::Commit
    );
    let woken = sitting.ask(json!({"op": "wait", "partner": partner}));
    assert_eq!(woken["status"], "shared", "{woken}");
    let pending = &woken["view"]["test"]["others_pending"];
    assert_eq!(pending[0]["id"], tonys, "{pending}");
    assert_eq!(pending[0]["investigator"], "tony");
    assert_eq!(pending[0]["title"], "Unexpected Courage");

    // Her pending card is in the session the table shows the human.
    let chosen = sitting.choose(&partner, &format!("commit:{patrices}"));
    assert_eq!(chosen["status"], "chosen", "{chosen}");
    let selected = sitting
        .rules
        .session
        .observe()
        .play
        .unwrap()
        .test
        .unwrap()
        .selected;
    assert!(selected.contains(&tonys) && selected.contains(&patrices));
    let ready = sitting.ready(&partner);
    assert_eq!(ready["status"], "ready", "{ready}");
    let state = sitting.shared(commitment);
    assert_eq!(
        state.outstanding(),
        [Tony],
        "Tony's readiness is outstanding"
    );
    assert_eq!(
        ready["view"]["shared"][0]["waiting_for"],
        json!(["Tony Morgan"])
    );

    // The human's change clears her readiness and wakes her.
    let waiting = sitting.wait(&partner);
    sitting.poll();
    assert!(sitting.take(waiting).is_none(), "Nothing changed for her");
    sitting.human(&format!("commit:{tonys}"));
    let woken = sitting.take(waiting).expect("Woken by the change");
    assert_eq!(woken["status"], "shared", "{woken}");
    let shared = &woken["view"]["shared"][0];
    assert_eq!(shared["you_are_ready"], false, "{shared}");
    assert_eq!(shared["cleared_by"], json!(["Tony Morgan"]));

    // The human's Confirm is his readiness: the test waits for hers.
    sitting.human(&format!("commit:{tonys}"));
    assert_eq!(sitting.human("commit:confirm"), HumanChoice::Ready);
    assert!(sitting.offered().contains(&"commit:confirm".to_owned()));
    assert_eq!(sitting.shared(commitment).outstanding(), [Patrice]);

    // Her change clears his; both ready on the same cards completes it.
    let toggled = sitting.choose(&partner, &format!("commit:{patrices}"));
    assert_eq!(toggled["status"], "chosen", "{toggled}");
    let state = sitting.shared(commitment);
    let human = state.of(&Controller::Human).unwrap();
    assert!(!human.ready);
    assert_eq!(human.cleared_by.as_deref(), Some(&[Patrice][..]));
    sitting.choose(&partner, &format!("commit:{patrices}"));
    sitting.ready(&partner);
    assert!(
        sitting.offered().contains(&"commit:confirm".to_owned()),
        "Only she is ready"
    );
    sitting.human("commit:confirm");
    let test = sitting.rules.session.observe().play.unwrap().test.unwrap();
    let committed: Vec<u16> = test.committed.iter().map(|card| card.card.id).collect();
    assert!(
        committed.contains(&tonys) && committed.contains(&patrices),
        "{committed:?}"
    );
    assert_eq!(
        sitting.rules.attributed.last(),
        Some(&("commit:confirm".to_owned(), Tony))
    );
}

/// Ticket #208, Reopen bound: a player who has been ready may change its part only
/// a small fixed number of times; at the limit a change is refused with the
/// current view, readiness is still accepted, and the decision still completes.
#[test]
fn a_player_reopens_a_shared_commitment_only_up_to_the_bound_then_may_only_be_ready() {
    const { assert!(REOPENINGS >= 1 && REOPENINGS <= 5) };
    let (session, tonys, patrices) = tonys_commitment_window();
    let mut sitting = Sitting::new(session, &[Patrice]);
    let partner = sitting.join("patrice");
    sitting.ask(json!({"op": "observe", "partner": partner}));
    let toggle = format!("commit:{patrices}");
    sitting.ready(&partner);
    for reopened in 1..=REOPENINGS {
        let changed = sitting.choose(&partner, &toggle);
        assert_eq!(
            changed["status"], "chosen",
            "Reopening {reopened}: {changed}"
        );
        let left = &changed["view"]["shared"][0]["reopenings_left"];
        assert_eq!(*left, REOPENINGS - reopened, "{changed}");
        assert_eq!(sitting.ready(&partner)["status"], "ready");
    }
    let revision = sitting.revision();
    let refused = sitting.choose(&partner, &toggle);
    assert_eq!(refused["status"], "refused", "{refused}");
    assert!(
        refused["error"].as_str().unwrap().contains("reopened"),
        "{refused}"
    );
    assert_eq!(
        refused["view"]["revision"], revision,
        "With the current view"
    );
    assert_eq!(sitting.revision(), revision, "Nothing changed");
    assert_eq!(sitting.ready(&partner)["status"], "ready");

    // The human is bound alike once he has been ready.
    sitting.human("commit:confirm");
    sitting.ready(&partner);
    assert!(
        !sitting.offered().contains(&"commit:confirm".to_owned()),
        "Both were ready: the test went ahead"
    );
    let _ = tonys;
    let (session, tonys, _) = tonys_commitment_window();
    let mut sitting = Sitting::new(session, &[Patrice]);
    let toggle = format!("commit:{tonys}");
    sitting.join("patrice");
    sitting.human("commit:confirm");
    for _ in 0..REOPENINGS {
        sitting.human(&toggle);
        sitting.human("commit:confirm");
    }
    let refused = sitting.human_try(&toggle);
    assert!(
        refused
            .as_ref()
            .is_err_and(|error| error.contains("reopened")),
        "{refused:?}"
    );
}

/// Ticket #208, Clue payments (RR p.7, Trapped 01108): each player sets only its
/// own investigators' clues; nothing is paid until the requirement is met and
/// every contributing player is ready on the same contributions.
#[test]
fn a_group_clue_payment_spends_once_the_requirement_is_met_and_every_contributor_is_ready() {
    let mut session = turn(Tony);
    session.place_for_test(Tony, 4, "01111");
    session.place_for_test(Patrice, 2, "01111");
    session.place_for_test(Jacqueline, 0, "01111");
    let mut sitting = Sitting::new(session, &[Patrice]);
    let partner = sitting.join("patrice");
    assert!(
        sitting
            .offered()
            .contains(&"act:pay:<contributions>".to_owned())
    );
    // A payment no one has proposed does not wake her during Tony's turn.
    let waiting = sitting.wait(&partner);
    sitting.poll();
    assert!(sitting.take(waiting).is_none());

    // She proposes her part; it wakes no one by itself but is visible.
    let proposed = sitting.choose(&partner, "act:pay:0:1:0");
    assert_eq!(proposed["status"], "ready", "{proposed}");
    let contributions = &proposed["view"]["shared"][0]["contributions"];
    assert_eq!(
        contributions[Patrice.index()]["clues"],
        1,
        "{contributions}"
    );
    assert_eq!(contributions[Patrice.index()]["yours"], true);
    let state = sitting.shared(payment);
    assert_eq!(state.clues[Patrice], 1);
    assert_eq!(state.outstanding(), [Tony]);

    // She cannot set Tony's clues, and the human cannot set hers.
    let theirs = sitting.choose(&partner, "act:pay:4:2:0");
    assert_eq!(theirs["status"], "refused", "{theirs}");
    assert!(
        sitting.human_try("act:pay:4:2:0").is_err(),
        "Patrice's pending part is 1"
    );

    // His part clears her readiness and wakes her; short of the requirement,
    // both ready pays nothing.
    let waiting = sitting.wait(&partner);
    assert_eq!(sitting.human("act:pay:4:1:0"), HumanChoice::Ready);
    let woken = sitting.take(waiting).expect("Woken by his part");
    assert_eq!(woken["status"], "shared", "{woken}");
    assert_eq!(sitting.ready(&partner)["status"], "ready");
    let clues = |sitting: &Sitting| -> Vec<u8> {
        sitting
            .rules
            .session
            .observe()
            .play
            .unwrap()
            .players
            .iter()
            .map(|player| player.clues)
            .collect()
    };
    assert_eq!(clues(&sitting), [4, 2, 0], "Five of six clues pay nothing");

    // Her change meets the requirement and clears his readiness; his readiness
    // on the same contributions pays.
    assert_eq!(sitting.choose(&partner, "act:pay:4:2:0")["status"], "ready");
    assert_eq!(clues(&sitting), [4, 2, 0], "He is not ready on her change");
    sitting.human("act:pay:4:2:0");
    assert_eq!(clues(&sitting), [0, 0, 0]);
    assert_eq!(
        sitting
            .rules
            .attributed
            .iter()
            .find(|(id, _)| id.starts_with("act:pay:"))
            .map(|(id, _)| id.as_str()),
        Some("act:pay:4:2:0")
    );
}

/// Ticket #208, Fast-card windows (RR p.3, p.22): a window closes only after every
/// player with an option has passed in succession, whichever order they pass in.
#[test]
fn a_window_closes_only_after_every_player_with_an_option_has_passed() {
    let mut session = turn(Tony);
    session.asset_for_test(Patrice, "06016");
    session.hand_for_test(Jacqueline, "04199");
    choose(&mut session, "action:ordinary:investigate");
    let mut sitting = Sitting::new(session, &[Patrice]);
    let partner = sitting.join("patrice");
    let opened = sitting.ask(json!({"op": "wait", "partner": partner}));
    assert_eq!(opened["status"], "decision", "{opened}");
    let ids = option_ids(&opened["view"]);
    assert!(ids.iter().any(|id| id.starts_with("violin:")), "{ids:?}");
    assert!(ids.contains(&"window:pass".to_owned()), "{ids:?}");
    assert!(!ids.iter().any(|id| id.starts_with("premonition:")));

    // The human passes first: the window waits for her.
    assert_eq!(sitting.human("window:pass"), HumanChoice::Ready);
    assert!(sitting.offered().contains(&"window:pass".to_owned()));
    assert_eq!(sitting.shared(window).outstanding(), [Patrice]);
    let passed = sitting.choose(&partner, "window:pass");
    assert_eq!(passed["status"], "ready", "{passed}");
    assert!(
        !sitting.offered().contains(&"window:pass".to_owned()),
        "Both passed: the window closed"
    );
    assert!(
        sitting
            .offered()
            .iter()
            .any(|id| id == "commit:confirm" || id.starts_with("commit:")),
        "{:?}",
        sitting.offered()
    );
}

/// Ticket #208: an action by any player restarts the succession. A pass made
/// before another player's action no longer counts; the passing player is woken
/// to pass again.
#[test]
fn an_action_in_a_window_restarts_the_succession_of_passes() {
    let mut session = turn(Tony);
    session.asset_for_test(Patrice, "06016");
    let premonition = session.hand_for_test(Jacqueline, "04199");
    choose(&mut session, "action:ordinary:investigate");
    let mut sitting = Sitting::new(session, &[Patrice]);
    let partner = sitting.join("patrice");
    sitting.ask(json!({"op": "observe", "partner": partner}));
    assert_eq!(sitting.ready(&partner)["status"], "ready");
    let waiting = sitting.wait(&partner);
    sitting.poll();
    assert!(sitting.take(waiting).is_none(), "She has passed");
    assert_eq!(
        sitting.human(&format!("premonition:{premonition}")),
        HumanChoice::Commit
    );
    while sitting.offered().iter().any(|id| id.starts_with("tokens:")) {
        let id = sitting.offered()[0].clone();
        sitting.human(&id);
    }
    let woken = sitting.take(waiting).expect("The action woke her");
    assert_eq!(woken["status"], "decision", "{woken}");
    assert!(
        sitting.offered().contains(&"window:pass".to_owned()),
        "Her earlier pass no longer closes the window"
    );
    let passed = sitting.choose(&partner, "window:pass");
    assert!(
        matches!(passed["status"].as_str(), Some("ready" | "chosen")),
        "{passed}"
    );
    assert!(
        !sitting.offered().contains(&"window:pass".to_owned()),
        "{:?}",
        sitting.offered()
    );
}

/// Joel's co-play session 1 (#202): a player window in the human's test waits on
/// a partner only when that partner's investigator has an option in it. Patrice's
/// Violin is a [fast] ability usable in any player window (06016); Tony holds no
/// fast option, so his partner is not woken.
#[test]
fn a_window_wakes_only_the_partners_whose_investigators_have_an_option_in_it() {
    let mut session = turn(Jacqueline);
    session.asset_for_test(Patrice, "06016");
    session.empty_hand_for_test(Tony);
    session.empty_hand_for_test(Jacqueline);
    session.hand_for_test(Patrice, "01093");
    choose(&mut session, "action:ordinary:investigate");
    let mut sitting = Sitting::new(session, &[Tony, Patrice]);
    let tonys = sitting.join("tony");
    let patrices = sitting.join("patrice");
    let tony_waits = sitting.wait(&tonys);
    let patrice_waits = sitting.wait(&patrices);
    sitting.poll();
    assert!(sitting.take(tony_waits).is_none(), "Tony has no option");
    let woken = sitting
        .take(patrice_waits)
        .expect("Patrice may use her Violin");
    assert_eq!(woken["status"], "decision", "{woken}");
    assert_eq!(
        sitting.host.awaited(&sitting.rules.session),
        [(Controller::Partner(patrices.clone()), Some(Patrice))]
    );
}

/// Ticket #208, Commit limits unchanged (RR p.26 ST.2; FAQ 2.5 "Signature Cards":
/// an investigator cannot commit another investigator's signature cards): another
/// investigator at the location commits one card; no player commits another
/// player's investigators' cards, Patrice's Violin (her signature, 06016) included.
#[test]
fn co_play_adds_no_commitment_the_rules_forbid() {
    let mut session = turn(Tony);
    let tonys = session.hand_for_test(Tony, "01093");
    let first = session.hand_for_test(Patrice, "01093");
    let violin = session.hand_for_test(Patrice, "06016");
    choose(&mut session, "action:ordinary:investigate");
    while session
        .observe()
        .choices
        .iter()
        .any(|choice| choice.id == "window:pass")
    {
        choose(&mut session, "window:pass");
    }
    let mut sitting = Sitting::new(session, &[Patrice]);
    let partner = sitting.join("patrice");
    let observed = sitting.ask(json!({"op": "observe", "partner": partner}));
    let ids = option_ids(&observed["view"]);
    assert!(ids.contains(&format!("commit:{violin}")), "{ids:?}");
    let theirs = sitting.choose(&partner, &format!("commit:{tonys}"));
    assert_eq!(theirs["status"], "refused", "{theirs}");
    assert!(
        !sitting
            .host
            .control()
            .human_may(&sitting.rules.session, &format!("commit:{violin}")),
        "The human cannot commit her signature Violin"
    );
    assert_eq!(
        sitting.choose(&partner, &format!("commit:{first}"))["status"],
        "chosen"
    );
    let after = sitting.ask(json!({"op": "observe", "partner": partner}));
    let ids = option_ids(&after["view"]);
    assert!(
        !ids.contains(&format!("commit:{violin}")),
        "One card from another investigator: {ids:?}"
    );
    let second = sitting.choose(&partner, &format!("commit:{violin}"));
    assert_eq!(second["status"], "refused", "{second}");
}

/// Ticket #208, Concurrency: a submission against an older revision, or readiness
/// on contributions the player has not seen, is refused with the current view;
/// nothing is silently rebased.
#[test]
fn a_stale_submission_in_a_shared_decision_is_refused_with_the_current_view() {
    let (session, tonys, patrices) = tonys_commitment_window();
    let mut sitting = Sitting::new(session, &[Patrice]);
    let partner = sitting.join("patrice");
    let seen = sitting.ask(json!({"op": "observe", "partner": partner}));
    let old = seen["view"]["revision"].as_u64().unwrap();
    sitting.human(&format!("commit:{tonys}"));
    for request in [
        json!({"op": "ready", "partner": partner, "revision": old}),
        json!({"op": "choose", "partner": partner, "revision": old, "id": "commit:confirm"}),
        json!({"op": "choose", "partner": partner, "revision": old, "id": format!("commit:{patrices}")}),
    ] {
        let refused = sitting.ask(request.clone());
        assert_eq!(refused["status"], "refused", "{request}: {refused}");
        assert!(
            refused["error"].as_str().unwrap().contains("stale"),
            "{refused}"
        );
        assert_eq!(refused["view"]["revision"], sitting.revision());
    }
    assert!(!sitting.shared(commitment).players[1].ready);

    // A payment's contribution changes without a new revision: readiness after
    // a change the partner has not seen is refused too.
    let mut session = turn(Tony);
    session.place_for_test(Tony, 4, "01111");
    session.place_for_test(Patrice, 2, "01111");
    let mut sitting = Sitting::new(session, &[Patrice]);
    let partner = sitting.join("patrice");
    sitting.ask(json!({"op": "observe", "partner": partner}));
    sitting.human("act:pay:4:0:0");
    let refused = sitting.ready(&partner);
    assert_eq!(refused["status"], "refused", "{refused}");
    assert!(
        refused["error"].as_str().unwrap().contains("changed"),
        "{refused}"
    );
    assert_eq!(
        sitting.ready(&partner)["status"],
        "ready",
        "Once it has seen it"
    );
}

/// Review fix A1: the library, not the table, computes the human's options, with
/// one rule for every listed option. Play contract, Shared decisions: in a group
/// clue payment each player decides only their own investigators' part, and The
/// Barrier's round-end decline is that payment's other outcome (01109, RR p.7). The
/// human may pay or decline exactly when one of the human's investigators can
/// contribute; Undo is never among the options of a decision.
#[test]
fn the_human_may_decline_the_barrier_only_when_taking_part_in_its_payment() {
    let ids = |sitting: &Sitting| -> Vec<String> {
        sitting
            .host
            .control()
            .human_choices(&sitting.rules.session)
            .into_iter()
            .map(|choice| choice.id)
            .collect()
    };
    let session =
        Session::with_hostile_fixture(crate::gathering::HostileFixture::GatheringRoundEnd);
    let listed = crate::gathering::GroupCluePayment::is_listed;

    // Every investigator is in the Hallway with clues: Tony's and Jacqueline's
    // player takes part beside Patrice's partner.
    let mut sitting = Sitting::new(session.clone(), &[Patrice]);
    sitting.join("patrice");
    let human = ids(&sitting);
    assert!(
        human.iter().any(|id| id == "round-end:decline-act"),
        "{human:?}"
    );
    assert!(human.iter().any(|id| listed(id)), "{human:?}");

    // Tony waits in the Cellar: only the partners' investigators, in the Hallway
    // with the nine clues The Barrier requires, can contribute.
    let mut session = session;
    session.place_for_test(Tony, 3, "01114");
    session.place_for_test(Patrice, 5, "01112");
    session.place_for_test(Jacqueline, 4, "01112");
    let mut sitting = Sitting::new(session, &[Patrice, Jacqueline]);
    sitting.join("patrice");
    sitting.join("jacqueline");
    let human = ids(&sitting);
    assert!(
        !human
            .iter()
            .any(|id| id == "round-end:decline-act" || listed(id)),
        "{human:?}"
    );
    for id in ["round-end:decline-act", "act:pay:0:5:4"] {
        assert!(
            !sitting.host.control().human_may(&sitting.rules.session, id),
            "{id}"
        );
    }
    assert!(!human.iter().any(|id| id == "undo"), "{human:?}");
}

/// F1, Joel's decision of 2026-11-13 ("strict": played as the rules have it), story
/// 41 and the play contract's Shared decisions. A player window comes before each
/// action of a turn, and play returns to it after each action (RR p.22 timing
/// chart; p.24 2.2.1); a [fast] ability such as Patrice's Violin may be used in any
/// player window (RR p.3, 06016). In Tony's turn, Patrice's player holds her Violin:
/// it is woken for the window, the human's action waits until it passes, and a fast
/// play instead moves the decision on, so the human decides again on the new state.
#[test]
fn a_partners_fast_option_holds_the_humans_turn_action_until_it_passes() {
    let mut session = turn(Tony);
    session.asset_for_test(Patrice, "06016");
    let mut sitting = Sitting::new(session, &[Patrice]);
    let partner = sitting.join("patrice");
    let resources = |sitting: &Sitting| {
        sitting.rules.session.observe().play.unwrap().players[Tony.index()].resources
    };

    let waits = sitting.wait(&partner);
    sitting.poll();
    let woken = sitting
        .take(waits)
        .expect("Patrice may use her Violin before Tony's action");
    assert_eq!(woken["status"], "decision", "{woken}");
    let options = option_ids(&woken["view"]);
    assert!(
        options.iter().any(|id| id.starts_with("violin:")),
        "{options:?}"
    );
    assert!(options.iter().any(|id| id == PASS_BEFORE), "{options:?}");
    assert!(
        !options.iter().any(|id| id.starts_with("action:")),
        "Tony's actions are the human's: {options:?}"
    );
    let window = sitting.shared(|kind| {
        matches!(
            kind,
            SharedKind::Before {
                decider: Tony,
                action: true
            }
        )
    });
    assert_eq!(window.outstanding(), [Patrice]);

    // The human's action is his part; it waits for Patrice's player to pass.
    let (revision, before) = (sitting.revision(), resources(&sitting));
    assert_eq!(
        sitting.human("action:ordinary:resource"),
        HumanChoice::Ready
    );
    assert_eq!(sitting.revision(), revision, "Held for the window");
    let passed = sitting.choose(&partner, PASS_BEFORE);
    assert_eq!(passed["status"], "ready", "{passed}");
    assert_eq!(sitting.revision(), revision + 1, "Applied once she passed");
    assert_eq!(resources(&sitting), before + 1);
    assert_eq!(
        sitting.rules.attributed.last(),
        Some(&("action:ordinary:resource".to_owned(), Tony))
    );

    // Back in the window before Tony's next action, as the answer to her pass told her,
    // she plays her Violin instead.
    assert_eq!(passed["view"]["decision"]["yours"], true, "{passed}");
    let violin = option_ids(&passed["view"])
        .into_iter()
        .find(|id| id.starts_with("violin:") && id.ends_with(":target:patrice:draw"))
        .expect("Her Violin, for herself");
    let revision = sitting.revision();
    assert_eq!(
        sitting.human("action:ordinary:resource"),
        HumanChoice::Ready
    );
    let played = sitting.choose(&partner, &violin);
    assert_eq!(played["status"], "chosen", "{played}");
    assert_eq!(sitting.revision(), revision + 1);
    assert_eq!(
        resources(&sitting),
        before + 1,
        "Tony's held action was not applied: he decides again"
    );
    // Her Violin is exhausted, so she holds no fast option: no one else is in the
    // window, and his action is applied at once.
    assert!(
        sitting
            .host
            .shared(&sitting.rules.session)
            .iter()
            .all(|state| !matches!(state.kind, SharedKind::Before { .. }))
    );
    assert_eq!(
        sitting.human("action:ordinary:resource"),
        HumanChoice::Commit
    );
    assert_eq!(resources(&sitting), before + 2);
}

/// F1: the window is the same with the roles reversed. In Patrice's partner's
/// turn, the human holds no fast option, so the partner's action is applied at
/// once, as before; a player with no option is never waited on.
#[test]
fn a_turn_waits_on_no_player_without_a_fast_option() {
    let mut session = turn(Patrice);
    session.asset_for_test(Patrice, "06016");
    let mut sitting = Sitting::new(session, &[Patrice]);
    let partner = sitting.join("patrice");
    assert!(sitting.host.shared(&sitting.rules.session).is_empty());
    let revision = sitting.revision();
    let chosen = sitting.choose(&partner, "action:ordinary:resource");
    assert_eq!(chosen["status"], "chosen", "{chosen}");
    assert_eq!(sitting.revision(), revision + 1);
}

/// Tony's turn with Patrice's Violin in play ([fast], usable in any player window:
/// 06016, RR p.3), Tony handed to a partner, which has joined.
fn tonys_partner_before_the_humans_violin() -> (Sitting, String) {
    let mut session = turn(Tony);
    session.asset_for_test(Patrice, "06016");
    let mut sitting = Sitting::new(session, &[Tony]);
    let partner = sitting.join("tony");
    (sitting, partner)
}

/// The answer to a submission that waits says how the choice `id` stands, and names it.
fn stands(answer: &Value, id: &str, status: &str) {
    assert_eq!(answer["choice"]["id"], id, "{answer}");
    assert_eq!(answer["choice"]["status"], status, "{answer}");
}

/// Tony's resources and hand size.
fn tonys_holdings(sitting: &Sitting) -> (u8, usize) {
    let play = sitting.rules.session.observe().play.unwrap();
    let tony = &play.players[Tony.index()];
    (tony.resources, tony.hand.len())
}

/// Review fix G1 (F1; a partner's command is cut off after Claude Code's 600 s or
/// Codex's five-minute window). The active player's choice that the turn's player
/// window holds is answered at once, `held`, naming it and whose passes it waits
/// for. It stays pending, and the partner's `wait` says `chosen` once it is applied.
/// A second choice while one is held replaces it, so at most one is applied.
#[test]
fn a_choice_held_for_the_turn_window_answers_held_and_wait_tells_when_it_is_applied() {
    let (mut sitting, partner) = tonys_partner_before_the_humans_violin();
    let (revision, before) = (sitting.revision(), tonys_holdings(&sitting));

    let held = sitting.choose(&partner, "action:ordinary:resource");
    assert_eq!(held["status"], "held", "{held}");
    let decision = &held["view"]["decision"];
    assert_eq!(
        decision["waits_for_passes"]["held"]["id"], "action:ordinary:resource",
        "{decision}"
    );
    assert_eq!(
        decision["waits_for_passes"]["waiting_for"],
        json!(["Patrice Hathaway"])
    );
    assert_eq!(decision["yours"], false, "It has decided: {decision}");
    assert_eq!(sitting.revision(), revision);

    // Its own held decision does not answer its wait.
    let waits = sitting.wait(&partner);
    sitting.poll();
    assert!(sitting.take(waits).is_none());

    // It changes its mind: the second choice replaces the first.
    let replaced = sitting.choose(&partner, "action:ordinary:draw");
    assert_eq!(replaced["status"], "held", "{replaced}");
    assert_eq!(
        replaced["view"]["decision"]["waits_for_passes"]["held"]["id"],
        "action:ordinary:draw"
    );

    // The human passes: the held choice is applied, once, and the wait says so.
    assert_eq!(sitting.human(PASS_BEFORE), HumanChoice::Ready);
    assert_eq!(sitting.revision(), revision + 1);
    let told = sitting.take(waits).expect("The wait tells the outcome");
    assert_eq!(told["status"], "chosen", "{told}");
    assert_eq!(
        tonys_holdings(&sitting),
        (before.0, before.1 + 1),
        "Only the held draw was applied"
    );
    assert_eq!(
        sitting.rules.attributed.last(),
        Some(&("action:ordinary:draw".to_owned(), Tony))
    );
    // It is told once: the next wait is for his next decision.
    let next = sitting.wait(&partner);
    let next = sitting.take(next).expect("His next action is his");
    assert_eq!(next["status"], "decision", "{next}");
}

/// Cuba Libre #201 and F1: a choice that waits for the table, and then meets an option no
/// player has passed on, is held for that pass and not applied over it. Patrice's partner
/// had passed; taken over while Tony's partner's choice waits, her Violin is the human's,
/// who has not.
#[test]
fn a_settling_choice_that_meets_another_players_option_is_held_for_its_pass() {
    let mut session = turn(Tony);
    session.asset_for_test(Patrice, "06016");
    let mut sitting = Sitting::new(session, &[Tony, Patrice]);
    let partner = sitting.join("tony");
    let patrices = sitting.join("patrice");
    let woken = sitting.wait(&patrices);
    assert_eq!(sitting.take(woken).unwrap()["status"], "decision");
    assert_eq!(sitting.ready(&patrices)["status"], "ready");
    let (revision, before) = (sitting.revision(), tonys_holdings(&sitting));
    sitting.rules.settled = false;
    let waits = sitting.send(&json!({
        "op": "choose", "partner": partner, "revision": revision,
        "id": "action:ordinary:resource", "wait": true,
    }));
    assert!(sitting.take(waits).is_none());
    sitting.hand(Patrice, false);
    sitting.rules.settled = true;
    sitting.poll();
    assert_eq!(sitting.revision(), revision, "Not applied over her option");
    assert!(sitting.take(waits).is_none());
    let view = sitting.ask(json!({"op": "observe", "partner": partner}))["view"].clone();
    assert_eq!(
        view["decision"]["waits_for_passes"]["held"]["id"],
        "action:ordinary:resource"
    );
    assert_eq!(view["decision"].get("settling"), None);

    assert_eq!(sitting.human(PASS_BEFORE), HumanChoice::Ready);
    assert_eq!(sitting.revision(), revision + 1);
    let told = sitting.take(waits).expect("Its wait tells the outcome");
    assert_eq!(told["status"], "chosen", "{told}");
    stands(&told, "action:ordinary:resource", "chosen");
    assert_eq!(tonys_holdings(&sitting), (before.0 + 1, before.1));
}

/// Cuba Libre #201: a choice then held for other players' passes takes the place of one
/// that waited for the table.
#[test]
fn a_choice_held_for_passes_replaces_one_that_waits_for_the_table() {
    let mut session = turn(Tony);
    session.asset_for_test(Patrice, "06016");
    let mut sitting = Sitting::new(session, &[Tony, Patrice]);
    let partner = sitting.join("tony");
    let patrices = sitting.join("patrice");
    let woken = sitting.wait(&patrices);
    assert_eq!(sitting.take(woken).unwrap()["status"], "decision");
    assert_eq!(sitting.ready(&patrices)["status"], "ready");
    let (revision, before) = (sitting.revision(), tonys_holdings(&sitting));
    sitting.rules.settled = false;
    let settling = sitting.choose(&partner, "action:ordinary:resource");
    assert_eq!(settling["status"], "settling", "{settling}");
    sitting.hand(Patrice, false);
    let held = sitting.choose(&partner, "action:ordinary:draw");
    assert_eq!(held["status"], "held", "{held}");
    sitting.rules.settled = true;
    sitting.poll();
    assert_eq!(sitting.revision(), revision);
    assert_eq!(sitting.human(PASS_BEFORE), HumanChoice::Ready);
    assert_eq!(sitting.revision(), revision + 1);
    assert_eq!(tonys_holdings(&sitting), (before.0, before.1 + 1));
}

/// A partner that has passed is asked again when a payment is proposed at the same
/// revision: it is told so, and then of its decision, as before Cuba Libre #201.
#[test]
fn a_partner_that_has_passed_is_told_again_when_a_payment_is_proposed() {
    let mut session = turn(Tony);
    session.asset_for_test(Patrice, "06016");
    session.place_for_test(Tony, 4, "01111");
    session.place_for_test(Patrice, 2, "01111");
    let mut sitting = Sitting::new(session, &[Patrice]);
    let partner = sitting.join("patrice");
    let woken = sitting.wait(&partner);
    assert_eq!(sitting.take(woken).unwrap()["status"], "decision");
    assert_eq!(sitting.ready(&partner)["status"], "ready");
    let waits = sitting.wait(&partner);
    assert!(sitting.take(waits).is_none());
    assert_eq!(sitting.human("act:pay:4:0:0"), HumanChoice::Ready);
    let proposed = sitting.take(waits).expect("The human proposed");
    assert_eq!(proposed["status"], "shared", "{proposed}");
    assert_eq!(proposed["view"]["decision"]["yours"], true, "{proposed}");
    let waits = sitting.wait(&partner);
    assert_eq!(sitting.take(waits).unwrap()["status"], "decision");
}

/// Review fix G1: a choice of its own applied at once, such as Undo, drops the one a
/// partner holds, and a new choice supersedes the news of an earlier one. Neither is told
/// to its next wait.
#[test]
fn a_choice_applied_at_once_drops_the_held_one_and_a_new_choice_its_news() {
    let (mut sitting, partner) = tonys_partner_before_the_humans_violin();
    let first = sitting.choose(&partner, "action:ordinary:resource");
    assert_eq!(first["status"], "held", "{first}");
    assert_eq!(sitting.human(PASS_BEFORE), HumanChoice::Ready);
    // Applied, and no wait has told it.
    let second = sitting.choose(&partner, "action:ordinary:resource");
    assert_eq!(second["status"], "held", "{second}");
    let waits = sitting.wait(&partner);
    assert!(sitting.take(waits).is_none(), "The first is old news");
    let undone = sitting.choose(&partner, "undo");
    assert_eq!(undone["status"], "chosen", "{undone}");
    sitting.poll();
    assert!(sitting.take(waits).is_none(), "The second is not released");
}

/// Partners are off until they are enabled, whoever is chosen for them.
#[test]
fn investigators_chosen_for_partners_are_the_humans_until_partners_are_enabled() {
    let mut host = Host::<u32>::new();
    let _ = host.set_selected(Patrice, true);
    assert!(host.control().solo());
    let _ = host.set_enabled(true);
    assert_eq!(host.control().controller(Patrice), Controller::Unclaimed);
    let _ = host.set_enabled(false);
    assert!(host.control().solo());
    assert!(host.selected(Patrice), "Remembered for the next time");
    let _ = host.set_enabled(true);
    assert_eq!(host.control().controller(Patrice), Controller::Unclaimed);
}

/// Cuba Libre #201, correction 6: `ready` and a choice held for other players' passes may
/// wait too, and `held` is never the word for a choice that waits for the table.
#[test]
fn readiness_and_a_choice_held_for_passes_may_wait_too() {
    let mut session = turn(Tony);
    session.asset_for_test(Patrice, "06016");
    let mut sitting = Sitting::new(session, &[Tony, Patrice]);
    let partner = sitting.join("tony");
    let patrices = sitting.join("patrice");
    let revision = sitting.revision();
    let tonys_wait = sitting.send(&json!({
        "op": "choose", "partner": partner, "revision": revision,
        "id": "action:ordinary:resource", "wait": true, "timeout_seconds": 60,
    }));
    assert!(sitting.take(tonys_wait).is_none(), "Held for her pass");
    sitting.now += Duration::from_secs(60);
    sitting.poll();
    let nothing = sitting.take(tonys_wait).expect("Its period ended");
    assert_eq!(nothing["status"], "nothing_yet", "{nothing}");
    stands(&nothing, "action:ordinary:resource", "held");

    let woken = sitting.wait(&patrices);
    assert_eq!(sitting.take(woken).unwrap()["status"], "decision");
    let passed = sitting.send(&json!({
        "op": "ready", "partner": patrices, "revision": revision, "wait": true,
    }));
    // Tony's action is applied, and its next window is hers again: told at once.
    let passed = sitting.take(passed).expect("Her next decision is there");
    assert_eq!(passed["status"], "ready", "{passed}");
    assert_eq!(passed["view"]["decision"]["yours"], true, "{passed}");
    assert_eq!(sitting.revision(), revision + 1);
}

/// Review fix G1 (F1: a fast play moves the decision on, so the active player
/// decides again; no one is silently rebased). When the human plays Patrice's
/// Violin first, the partner's held choice is released, not applied, and its
/// `wait` says so with the reason, on a view where the decision is its own again.
#[test]
fn a_held_choice_is_released_when_a_fast_play_moves_the_decision_on() {
    let (mut sitting, partner) = tonys_partner_before_the_humans_violin();
    let before = tonys_holdings(&sitting);
    let held = sitting.choose(&partner, "action:ordinary:resource");
    assert_eq!(held["status"], "held", "{held}");
    let waits = sitting.wait(&partner);
    let violin = sitting
        .offered()
        .into_iter()
        .find(|id| id.starts_with("violin:") && id.ends_with(":target:patrice:draw"))
        .expect("Her Violin, for herself");
    assert_eq!(sitting.human(&violin), HumanChoice::Commit);
    let told = sitting.take(waits).expect("The wait tells the release");
    assert_eq!(told["status"], "released", "{told}");
    assert!(
        told["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("not applied")),
        "{told}"
    );
    assert_eq!(told["view"]["decision"]["yours"], true, "{told}");
    assert_eq!(tonys_holdings(&sitting).0, before.0, "Nothing was rebased");
    // Cuba Libre #201, correction 20: nobody may have read that wait, so the next tells it
    // again, with a complete view; an answer that is no wait's ends that.
    let again = sitting.wait(&partner);
    let again = sitting.take(again).expect("Told again");
    assert_eq!(again["status"], "released", "{again}");
    assert_eq!(again["reason"], told["reason"]);
    assert!(again["view"].get("changes").is_none(), "{again}");
    let seen = sitting.ask(json!({"op": "observe", "partner": partner}));
    assert_eq!(seen["released"], told["reason"]);
    let refused = sitting.wait(&partner);
    let refused = sitting.take(refused).expect("It knows of its decision");
    assert_eq!(refused["status"], "refused", "{refused}");
}

/// Cuba Libre #201, correction 20: a submission that takes the place of a held choice
/// nobody was told was released tells it; and the choice of a submission's wait is said to
/// be released when it is.
#[test]
fn a_choice_held_for_passes_and_released_is_told_by_the_next_submission() {
    for waits in [false, true] {
        let (mut sitting, partner) = tonys_partner_before_the_humans_violin();
        let revision = sitting.revision();
        let chosen = sitting.send(&json!({
            "op": "choose", "partner": partner, "revision": revision,
            "id": "action:ordinary:resource", "wait": waits,
        }));
        let violin = sitting
            .offered()
            .into_iter()
            .find(|id| id.starts_with("violin:") && id.ends_with(":target:patrice:draw"))
            .expect("Her Violin, for herself");
        assert_eq!(sitting.human(&violin), HumanChoice::Commit);
        if waits {
            let released = sitting.take(chosen).expect("The wait tells the release");
            assert_eq!(released["status"], "released", "{released}");
            stands(&released, "action:ordinary:resource", "released");
            continue;
        }
        assert_eq!(sitting.take(chosen).unwrap()["status"], "held");
        let next = sitting.choose(&partner, "action:ordinary:draw");
        assert!(
            next["released"]
                .as_str()
                .is_some_and(|reason| reason.contains("Your held choice, ")
                    && reason.contains("not applied")),
            "{next}"
        );
    }
}

/// Cuba Libre #201: readiness that waits is said to be cleared once another player's
/// change has cleared it, and over once its shared decision is.
#[test]
fn the_readiness_of_a_wait_is_said_as_it_stands() {
    let (session, tonys, _) = tonys_commitment_window();
    let mut sitting = Sitting::new(session, &[Patrice]);
    let partner = sitting.join("patrice");
    let ready = |sitting: &mut Sitting, period: u64| {
        let opened = sitting.ask(json!({"op": "observe", "partner": partner}));
        let revision = opened["view"]["revision"].clone();
        sitting.send(&json!({
            "op": "ready", "partner": partner, "revision": revision, "wait": true,
            "timeout_seconds": period,
        }))
    };
    let waits = ready(&mut sitting, 60);
    sitting.now += Duration::from_secs(60);
    sitting.poll();
    let nothing = sitting.take(waits).expect("Its period ended");
    assert_eq!(nothing["choice"], json!({"status": "ready"}), "{nothing}");

    let waits = ready(&mut sitting, 60);
    sitting.human(&format!("commit:{tonys}"));
    let cleared = sitting.take(waits).expect("Woken by the change");
    assert_eq!(cleared["status"], "shared", "{cleared}");
    assert_eq!(cleared["choice"], json!({"status": "cleared"}), "{cleared}");

    let waits = ready(&mut sitting, 60);
    sitting.human("commit:confirm");
    sitting.now += Duration::from_secs(60);
    sitting.poll();
    let over = sitting.take(waits).expect("Answered");
    assert_eq!(over["choice"], json!({"status": "over"}), "{over}");
}

/// #296: a partner's message comes with the next event that ends a wait, and leaves each
/// as it was: a change to a shared decision, and what became of a held choice.
#[test]
fn a_partners_message_comes_with_shared_news_and_a_held_choices_outcome() {
    /// Another partner says `text`, and Tony's wait stays held.
    fn says(sitting: &mut Sitting, partner: &str, text: &str, waiting: u32) {
        let said = sitting.ask(json!({"op": "say", "partner": partner, "text": text}));
        assert_eq!(said["status"], "said", "{said}");
        sitting.poll();
        assert!(sitting.take(waiting).is_none(), "A partner said {text}");
    }
    let heard = |answer: &Value| answer["view"]["table_talk"][0]["text"].clone();

    let (session, _, card) = tonys_commitment_window();
    let mut sitting = Sitting::new(session, &[Tony, Patrice]);
    let tonys = sitting.join("tony");
    let patrices = sitting.join("patrice");
    assert_eq!(sitting.ready(&tonys)["status"], "ready");
    let waiting = sitting.wait(&tonys);
    let text = "I can help with that test.";
    says(&mut sitting, &patrices, text, waiting);
    let committed = sitting.choose(&patrices, &format!("commit:{card}"));
    assert_eq!(committed["status"], "chosen", "{committed}");
    sitting.poll();
    let woken = sitting.take(waiting).expect("Her change woke him");
    assert_eq!(woken["status"], "shared", "{woken}");
    assert_eq!(heard(&woken), text);

    for (id, status) in [(PASS_BEFORE, "chosen"), ("violin:", "released")] {
        let mut session = turn(Tony);
        session.asset_for_test(Patrice, "06016");
        // Patrice, whose pass his choice waits for, is the human's.
        let mut sitting = Sitting::new(session, &[Tony, Jacqueline]);
        let tonys = sitting.join("tony");
        let jacquelines = sitting.join("jacqueline");
        let held = sitting.choose(&tonys, "action:ordinary:resource");
        assert_eq!(held["status"], "held", "{held}");
        let waiting = sitting.wait(&tonys);
        let text = "One moment.";
        says(&mut sitting, &jacquelines, text, waiting);
        let id = sitting
            .offered()
            .into_iter()
            .chain([PASS_BEFORE.to_owned()])
            .find(|option| option.starts_with(id))
            .unwrap_or_else(|| panic!("{id}"));
        sitting.human(&id);
        let told = sitting.take(waiting).expect("What became of his choice");
        assert_eq!(told["status"], status, "{told}");
        assert_eq!(heard(&told), text);
    }
}

/// Cuba Libre #201, correction 20: readiness is a submission, and an accepted one ends its
/// session's listening wait.
#[test]
fn accepted_readiness_ends_the_sessions_listening_wait() {
    let (session, _, _) = tonys_commitment_window();
    let mut sitting = Sitting::new(session, &[Patrice]);
    let partner = sitting.join("patrice");
    let listening = sitting.send(&json!({"op": "wait", "partner": partner, "listen": true}));
    assert!(sitting.take(listening).is_none());
    assert_eq!(sitting.ready(&partner)["status"], "ready");
    let ended = sitting.take(listening).expect("Ended at once");
    assert_eq!(ended["status"], "replaced", "{ended}");
}

/// Review round 3, T1 (play contract: Take over returns an investigator at once), as
/// #295 left it. The partner's choice for Tony is held for the human's pass; the human
/// takes Tony over instead. Its pending wait answers that its session ended, naming the
/// choice that was not applied, and the held choice is never applied: Tony's next
/// action is the human's.
#[test]
fn taking_over_leaves_the_partners_held_choice_unapplied() {
    let (mut sitting, partner) = tonys_partner_before_the_humans_violin();
    let (revision, before) = (sitting.revision(), tonys_holdings(&sitting));
    let held = sitting.choose(&partner, "action:ordinary:resource");
    assert_eq!(held["status"], "held", "{held}");
    let waits = sitting.wait(&partner);

    sitting.hand(Tony, false);
    sitting.poll();
    let told = sitting.take(waits).expect("The wait tells the take-over");
    assert_eq!(told["status"], "closed", "{told}");
    let reason = told["reason"].as_str().unwrap();
    assert!(reason.contains("The table took Tony Morgan over"), "{told}");
    assert!(
        reason.contains("Your held choice, ") && reason.contains("was not applied"),
        "{told}"
    );
    assert_eq!(sitting.revision(), revision, "Not applied");
    assert_eq!(tonys_holdings(&sitting), before, "Not applied");

    // Tony's next action is the human's own, applied at once, and the held one
    // never reaches the table, even once the decision moves on.
    assert_eq!(sitting.human("action:ordinary:draw"), HumanChoice::Commit);
    assert_eq!(sitting.revision(), revision + 1);
    assert_eq!(
        tonys_holdings(&sitting),
        (before.0, before.1 + 1),
        "Only his draw was applied"
    );
    assert!(
        sitting.rules.attributed.is_empty(),
        "{:?}",
        sitting.rules.attributed
    );
}

/// The human's choice for Tony is held for Patrice's player's pass when he hands Tony
/// over (play contract: he may, during play). The choice is released, not applied,
/// and he is told why; he is not asked to choose again, since Tony's decision is no
/// longer his. Her pass afterwards applies nothing.
#[test]
fn handing_an_investigator_over_leaves_the_humans_held_choice_for_it_unapplied() {
    let mut session = turn(Tony);
    session.asset_for_test(Patrice, "06016");
    let mut sitting = Sitting::new(session, &[Patrice]);
    let partner = sitting.join("patrice");
    let (revision, before) = (sitting.revision(), tonys_holdings(&sitting));
    assert_eq!(
        sitting.human("action:ordinary:resource"),
        HumanChoice::Ready
    );
    assert_eq!(
        sitting.host.human_held(&sitting.rules.session),
        Some("action:ordinary:resource")
    );

    sitting.hand(Tony, true);
    sitting.poll();
    assert_eq!(sitting.host.human_held(&sitting.rules.session), None);
    let told = sitting
        .host
        .human_released(&sitting.rules.session)
        .expect("He is told of the release");
    assert!(
        told.contains("was not applied: the investigator it was for is no longer yours"),
        "{told}"
    );
    assert!(!told.contains("Choose again"), "{told}");

    let passed = sitting.choose(&partner, PASS_BEFORE);
    assert_eq!(passed["status"], "ready", "{passed}");
    sitting.poll();
    assert_eq!(sitting.revision(), revision, "Not applied");
    assert_eq!(tonys_holdings(&sitting), before, "Not applied");
    assert!(
        sitting.rules.attributed.is_empty(),
        "{:?}",
        sitting.rules.attributed
    );
}

/// Review fix G3 (CODING_STANDARDS.md: presentation does not filter, merge or
/// auto-pick choices). The library gives the human's options in a turn's player
/// window, his pass among them, and the table only renders them. In Tony's
/// partner's turn the human holds Patrice's Violin: his options are her Violin and
/// his pass before Tony's action, none of Tony's actions. In his own turn he has no
/// pass to make.
#[test]
fn the_humans_options_in_another_players_turn_window_include_his_pass() {
    let (sitting, _) = tonys_partner_before_the_humans_violin();
    let human = sitting.host.control().human_choices(&sitting.rules.session);
    let pass = human
        .iter()
        .find(|choice| choice.id == PASS_BEFORE)
        .unwrap_or_else(|| panic!("His pass: {human:?}"));
    assert_eq!(pass.label, "Pass before Tony Morgan's action");
    assert!(human.iter().any(|choice| choice.id.starts_with("violin:")));
    assert!(!human.iter().any(|choice| choice.id.starts_with("action:")));

    let mut session = turn(Tony);
    session.asset_for_test(Patrice, "06016");
    let mut sitting = Sitting::new(session, &[Patrice]);
    sitting.join("patrice");
    let human = sitting.host.control().human_choices(&sitting.rules.session);
    assert!(
        !human.iter().any(|choice| choice.id == PASS_BEFORE),
        "{human:?}"
    );
}

/// Review fix G4. RR p.3 "Act Deck and Agenda Deck": the investigators advance the
/// act by spending its requisite clues as a group, normally as a [free] player
/// ability (so in any player window, p.22), and any or all may contribute (Trapped,
/// 01108). An act clue payment is a group payment that a player able to contribute
/// proposes, as #208's shared payment, and proposing wakes the others; its
/// possibility alone makes no one a participant in a turn's player window, however
/// many players could contribute. The active player's own payment is its part of
/// that group payment, which the window does not hold.
#[test]
fn a_possible_act_payment_makes_no_one_a_turn_window_participant() {
    // In Tony's turn, the human's, only Patrice's partner can pay Trapped.
    let mut session = turn(Tony);
    session.place_for_test(Tony, 0, "01111");
    session.place_for_test(Patrice, 6, "01111");
    session.place_for_test(Jacqueline, 0, "01111");
    let mut sitting = Sitting::new(session, &[Patrice]);
    let partner = sitting.join("patrice");
    assert!(
        sitting
            .offered()
            .contains(&"act:pay:<contributions>".to_owned())
    );
    assert!(sitting.host.shared(&sitting.rules.session).is_empty());
    let waits = sitting.wait(&partner);
    sitting.poll();
    assert!(
        sitting.take(waits).is_none(),
        "The possibility wakes no one"
    );
    let revision = sitting.revision();
    assert_eq!(
        sitting.human("action:ordinary:resource"),
        HumanChoice::Commit,
        "Not held for her"
    );
    assert_eq!(sitting.revision(), revision + 1);

    // In Tony's partner's turn the human holds Patrice's Violin, and only Tony can
    // pay: the partner's payment is applied, not held for the human's pass.
    let (mut sitting, partner) = tonys_partner_before_the_humans_violin();
    sitting.rules.session.place_for_test(Tony, 6, "01111");
    sitting.rules.session.place_for_test(Patrice, 0, "01111");
    sitting.rules.session.place_for_test(Jacqueline, 0, "01111");
    let paid = sitting.choose(&partner, "act:pay:6:0:0");
    assert_eq!(paid["status"], "chosen", "{paid}");
}

#[test]
fn a_ready_clue_contributor_can_listen_without_a_timeout() {
    let mut session = turn(Jacqueline);
    session.place_for_test(Tony, 1, "01111");
    session.place_for_test(Patrice, 3, "01111");
    session.place_for_test(Jacqueline, 2, "01111");
    let mut sitting = Sitting::new(session, &[Patrice, Jacqueline]);
    sitting.join("patrice");
    let partner = sitting.join("jacqueline");
    let revision = sitting.revision();

    let ready = sitting.ask(json!({
        "op": "choose", "partner": partner, "revision": revision,
        "id": "act:pay:0:0:2", "wait": true,
    }));
    assert_eq!(ready["status"], "ready", "{ready}");
    assert_eq!(ready["view"]["decision"]["yours"], true);
    let payment = &ready["view"]["shared"][0];
    assert_eq!(payment["kind"], "clue_payment");
    assert_eq!(payment["you_are_ready"], true);
    assert_eq!(
        payment["waiting_for"],
        json!(["Tony Morgan", "Patrice Hathaway"])
    );
    let hint = payment["how"].as_str().unwrap();
    assert!(hint.contains("wait PARTNER --listen"), "{hint}");
    assert!(hint.contains("without a timeout"), "{hint}");
    assert!(hint.contains("available action"), "{hint}");

    let listen = sitting.send(&json!({"op": "wait", "partner": partner, "listen": true}));
    sitting.now += Duration::from_secs(16 * 60);
    sitting.poll();
    assert!(sitting.take(listen).is_none(), "The idle listen completed");

    assert_eq!(sitting.human("act:pay:1:0:2"), HumanChoice::Ready);
    let wake = sitting.take(listen).expect("Tony changed his contribution");
    assert_eq!(wake["status"], "shared", "{wake}");
    let payment = &wake["view"]["shared"][0];
    assert_eq!(payment["you_are_ready"], false);
    let hint = payment["how"].as_str().unwrap();
    assert!(hint.contains("act:pay:TONY:PATRICE:JACQUELINE"), "{hint}");
    assert!(!hint.contains("wait PARTNER --listen"), "{hint}");
}

#[test]
fn a_ready_clue_contributor_must_first_answer_their_fast_window() {
    let mut session = turn(Tony);
    session.asset_for_test(Patrice, "06016");
    session.place_for_test(Tony, 4, "01111");
    session.place_for_test(Patrice, 2, "01111");
    session.place_for_test(Jacqueline, 0, "01111");
    let mut sitting = Sitting::new(session, &[Patrice]);
    let partner = sitting.join("patrice");

    let ready = sitting.choose(&partner, "act:pay:0:2:0");
    assert_eq!(ready["status"], "ready", "{ready}");
    let shared = ready["view"]["shared"].as_array().unwrap();
    let window = shared
        .iter()
        .find(|entry| entry["before_action_of"] == "Tony Morgan")
        .expect("Patrice still has her Violin option before Tony's action");
    assert_eq!(window["you_are_ready"], false);
    let payment = shared
        .iter()
        .find(|entry| entry["kind"] == "clue_payment")
        .unwrap();
    assert_eq!(payment["you_are_ready"], true);
    let hint = payment["how"].as_str().unwrap();
    assert!(hint.contains("Use an option or pass"), "{hint}");
    assert!(!hint.contains("--listen"), "{hint}");

    let pass = sitting.choose(&partner, window["ready_with"].as_str().unwrap());
    assert_eq!(pass["status"], "ready", "{pass}");
    let payment = pass["view"]["shared"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["kind"] == "clue_payment")
        .unwrap();
    assert_eq!(payment["you_are_ready"], true);
    let hint = payment["how"].as_str().unwrap();
    assert!(
        hint.contains("wait PARTNER --listen without a timeout"),
        "{hint}"
    );
}

/// Review fix H2 (F1; play contract, Shared decisions): the active player's view
/// names whose passes its next choice waits for in a field of its own, so that never
/// displaces another note. In Tony's partner's turn, the human holds Patrice's Violin
/// ([fast], usable in any player window: 06016, RR p.3), and Tony and Patrice could
/// pay Trapped's clues as a group (01108; RR p.3 "Act Deck and Agenda Deck": any or
/// all investigators may contribute), which no one has proposed: both are said.
#[test]
fn the_turn_window_is_said_beside_a_possible_clue_payment() {
    let mut session = turn(Tony);
    session.asset_for_test(Patrice, "06016");
    session.place_for_test(Tony, 4, "01111");
    session.place_for_test(Patrice, 2, "01111");
    session.place_for_test(Jacqueline, 0, "01111");
    let mut sitting = Sitting::new(session, &[Tony]);
    let partner = sitting.join("tony");
    let observed = sitting.ask(json!({"op": "observe", "partner": partner}));
    let decision = &observed["view"]["decision"];
    assert!(
        decision["note"]
            .as_str()
            .is_some_and(|note| note.contains("group clue payment")),
        "{decision}"
    );
    let window = &decision["waits_for_passes"];
    assert_eq!(window["before_action_of"], "Tony Morgan", "{decision}");
    assert_eq!(
        window["waiting_for"],
        json!(["Patrice Hathaway"]),
        "{decision}"
    );
}

/// Tony's turn with every hand empty and Jacqueline at `jacqueline`, everyone
/// else in the Study, where everyone starts.
fn tonys_empty_handed_turn(jacqueline: &str) -> Session {
    let mut session = turn(Tony);
    for who in Investigator::ALL {
        session.empty_hand_for_test(who);
    }
    session.place_for_test(Jacqueline, 0, jacqueline);
    session
}

/// Tony investigates the Study, and the table reaches his chaos-token reveal, each
/// step taken by whichever player it belongs to: the human, or the one partner,
/// which plays `who`.
fn at_tonys_token_reveal(session: Session, who: Investigator) -> (Sitting, String) {
    let mut sitting = Sitting::new(session, &[who]);
    let partner = sitting.join(who.id());
    let step = |sitting: &mut Sitting, id: &str| {
        if sitting.host.control().human_may(&sitting.rules.session, id) {
            assert_eq!(sitting.human(id), HumanChoice::Commit, "{id}");
        } else {
            let stepped = sitting.choose(&partner, id);
            assert_eq!(stepped["status"], "chosen", "{id}: {stepped}");
        }
    };
    step(&mut sitting, "action:ordinary:investigate");
    for _ in 0..8 {
        let offered = sitting.offered();
        if offered.iter().any(|id| id == "test:reveal") {
            return (sitting, partner);
        }
        let id = ["window:pass", "test-card:pass", "commit:confirm"]
            .into_iter()
            .find(|id| offered.iter().any(|offered| offered == id))
            .unwrap_or_else(|| panic!("No step toward the reveal: {offered:?}"));
        step(&mut sitting, id);
    }
    panic!("Did not reach the reveal: {:?}", sitting.offered());
}

/// Tony's partner at his reveal, with the human's Jacqueline beside him.
fn tonys_partner_at_his_token_reveal() -> (Sitting, String) {
    at_tonys_token_reveal(tonys_empty_handed_turn(STUDY), Tony)
}

const STUDY: &str = "01111";

/// S1, Joel's co-play session 2 (#202, comment 6867031634; story 41; the play
/// contract's "Automation must not silently discard an opportunity"; F1, "strict:
/// that's how it's supposed to be played legally"). Jacqueline Fine (60401):
/// "[reaction] When an investigator at your location would reveal any number of
/// chaos tokens: Reveal 2 additional tokens…". A "when" reaction is used after its
/// condition initiates but before its impact resolves, optionally, by the player
/// controlling the card (RR p.3 "Triggered Abilities"; p.21 "When"). So in Tony's
/// partner's reveal, the human's Jacqueline is a participant: the partner's reveal
/// is held, answered `held`, until the human passes, and is then applied.
#[test]
fn a_partners_token_reveal_is_held_until_the_human_passes_on_jacquelines_reaction() {
    let (mut sitting, partner) = tonys_partner_at_his_token_reveal();
    let revision = sitting.revision();
    let human = sitting.host.control().human_choices(&sitting.rules.session);
    assert!(
        human.iter().any(|choice| choice.id == "tokens:jacqueline"),
        "{human:?}"
    );

    let held = sitting.choose(&partner, "test:reveal");
    assert_eq!(held["status"], "held", "{held}");
    assert_eq!(sitting.revision(), revision, "Not revealed yet");
    assert!(
        sitting.offered().iter().any(|id| id == "tokens:jacqueline"),
        "Her opportunity is still open"
    );
    let waits = sitting.wait(&partner);
    sitting.poll();
    assert!(sitting.take(waits).is_none(), "Held, not applied");

    assert_eq!(sitting.human(PASS_BEFORE), HumanChoice::Ready);
    assert_eq!(sitting.revision(), revision + 1, "Applied once she passed");
    let told = sitting.take(waits).expect("The wait tells the outcome");
    assert_eq!(told["status"], "chosen", "{told}");
    assert_eq!(
        sitting.rules.attributed.last(),
        Some(&("test:reveal".to_owned(), Tony))
    );
}

/// S1 with F1's "no silent rebasing": the human uses Jacqueline's reaction (60401)
/// instead of passing, which changes the reveal, so the partner's held reveal is
/// released, not applied, its wait says why, and it decides again on the new
/// reveal, where no other player holds an option.
#[test]
fn a_partners_held_reveal_is_released_when_the_human_uses_jacquelines_reaction() {
    let (mut sitting, partner) = tonys_partner_at_his_token_reveal();
    let revision = sitting.revision();
    let held = sitting.choose(&partner, "test:reveal");
    assert_eq!(held["status"], "held", "{held}");
    let applied = sitting.rules.attributed.len();
    let waits = sitting.wait(&partner);

    assert_eq!(sitting.human("tokens:jacqueline"), HumanChoice::Commit);
    assert_eq!(sitting.revision(), revision + 1, "Only her reaction");
    let told = sitting.take(waits).expect("The wait tells the release");
    assert_eq!(told["status"], "released", "{told}");
    assert!(
        told["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("not applied")),
        "{told}"
    );
    assert_eq!(told["view"]["decision"]["yours"], true, "{told}");
    assert_eq!(sitting.rules.attributed.len(), applied, "Nothing rebased");

    let again = sitting.choose(&partner, "test:reveal");
    assert_eq!(again["status"], "chosen", "{again}");
}

/// S1 applies both ways: a partner's option in the human's decision holds the
/// human's choice. The human plays Tony and a partner plays Jacqueline, beside him
/// (60401; RR p.3 "Triggered Abilities"). The human's reveal is held; the partner
/// is woken for the decision, sees what its pass comes before, and once it passes
/// the human's reveal is applied.
#[test]
fn the_humans_token_reveal_is_held_until_a_partners_jacqueline_passes() {
    let (mut sitting, partner) = at_tonys_token_reveal(tonys_empty_handed_turn(STUDY), Jacqueline);
    let revision = sitting.revision();
    assert_eq!(sitting.human("test:reveal"), HumanChoice::Ready);
    assert_eq!(sitting.revision(), revision, "Held for her pass");
    assert_eq!(
        sitting.host.human_held(&sitting.rules.session),
        Some("test:reveal")
    );

    let woken = sitting.ask(json!({"op": "wait", "partner": partner}));
    assert_eq!(woken["status"], "decision", "{woken}");
    let options = woken["view"]["decision"]["options"].as_array().unwrap();
    assert!(
        options
            .iter()
            .any(|option| option["id"] == "tokens:jacqueline"),
        "{options:?}"
    );
    let pass = options
        .iter()
        .find(|option| option["id"] == PASS_BEFORE)
        .unwrap_or_else(|| panic!("Her pass: {options:?}"));
    assert_eq!(
        pass["label"],
        "Pass before Tony Morgan's decision (marks you ready)"
    );
    let window = woken["view"]["shared"]
        .as_array()
        .unwrap()
        .iter()
        .find(|shared| shared["ready_with"] == PASS_BEFORE)
        .unwrap_or_else(|| panic!("Its shared decision: {woken}"));
    assert_eq!(window["before_decision_of"], "Tony Morgan", "{window}");

    let passed = sitting.choose(&partner, PASS_BEFORE);
    assert_eq!(passed["status"], "ready", "{passed}");
    assert_eq!(sitting.revision(), revision + 1, "Applied once she passed");
}

/// S1: never wait on a phantom. Jacqueline is in the Hallway, not at Tony's
/// location, so her reaction is not listed (60401: "an investigator at your
/// location"), and the partner's reveal is applied at once.
#[test]
fn a_reveal_waits_on_no_player_without_an_option_in_it() {
    let (mut sitting, partner) = at_tonys_token_reveal(tonys_empty_handed_turn("01112"), Tony);
    assert!(
        !sitting
            .offered()
            .iter()
            .any(|id| id.starts_with("tokens:jacqueline")),
        "{:?}",
        sitting.offered()
    );
    assert!(sitting.host.shared(&sitting.rules.session).is_empty());
    let revision = sitting.revision();
    let chosen = sitting.choose(&partner, "test:reveal");
    assert_eq!(chosen["status"], "chosen", "{chosen}");
    assert_eq!(sitting.revision(), revision + 1);
}

/// S1: every decision that lists another player's option beside the deciding
/// investigator's, with no pass, holds the deciding partner's choice for the human's
/// pass, and the human's options there name his pass and what it comes before.
/// Each list, with the option that makes the human a participant:
/// - the player window before each action of a turn (RR p.22, p.24 2.2.1):
///   Premonition (04199, "Fast. Play during any player window") and Patrice's
///   Violin (06016, a [fast] ability) in Tony's turn;
/// - a drawn encounter card's revelation: A Test of Will (60513, "Play when an
///   investigator at your location draws a non-weakness treachery card"; RR p.24
///   1.4: the drawer resolves the card);
/// - a chaos-token reveal: Jacqueline Fine's reaction (60401; RR p.3).
///
/// A window that lists its own pass (a test's player windows, a phase's, an outcome
/// or defeat reaction window, the commitment) is a shared decision every player
/// with an option passes in already (#208).
#[test]
fn every_list_with_the_humans_option_holds_the_deciding_partners_choice() {
    struct Case {
        list: &'static str,
        sitting: Sitting,
        partner: String,
        decider: Investigator,
        theirs: &'static str,
        human: &'static str,
        before: &'static str,
    }
    let in_tonys_turn = |prepare: fn(&mut Session)| {
        let mut session = turn(Tony);
        prepare(&mut session);
        let mut sitting = Sitting::new(session, &[Tony]);
        let partner = sitting.join("tony");
        (sitting, partner)
    };
    let (premonition, premonition_partner) = in_tonys_turn(|session| {
        session.hand_for_test(Jacqueline, "04199");
    });
    let (violin, violin_partner) = in_tonys_turn(|session| {
        session.asset_for_test(Patrice, "06016");
    });
    let (reveal, reveal_partner) = tonys_partner_at_his_token_reveal();
    let (revelation, revelation_partner) = {
        let mut session = Session::with_hostile_fixture(
            crate::gathering::HostileFixture::PatriceCancellationVision,
        );
        let play = session.observe().play.unwrap();
        assert_eq!(play.pending_revelation.as_ref().unwrap().drawn_by, Patrice);
        let drawers = play.players[Patrice.index()].location.clone();
        session.hand_for_test(Tony, "60513");
        session.place_for_test(Tony, 0, &drawers);
        let mut sitting = Sitting::new(session, &[Patrice]);
        let partner = sitting.join("patrice");
        (sitting, partner)
    };
    let cases = [
        Case {
            list: "turn window, Premonition",
            sitting: premonition,
            partner: premonition_partner,
            decider: Tony,
            theirs: "action:ordinary:resource",
            human: "premonition:",
            before: "Tony Morgan's action",
        },
        Case {
            list: "turn window, Patrice's Violin",
            sitting: violin,
            partner: violin_partner,
            decider: Tony,
            theirs: "action:ordinary:resource",
            human: "violin:",
            before: "Tony Morgan's action",
        },
        Case {
            list: "chaos-token reveal, Jacqueline's reaction",
            sitting: reveal,
            partner: reveal_partner,
            decider: Tony,
            theirs: "test:reveal",
            human: "tokens:jacqueline",
            before: "Tony Morgan's decision",
        },
        Case {
            list: "revelation, A Test of Will",
            sitting: revelation,
            partner: revelation_partner,
            decider: Patrice,
            theirs: "revelation:resolve",
            human: "test-of-will:",
            before: "Patrice Hathaway's decision",
        },
    ];
    for Case {
        list,
        mut sitting,
        partner,
        decider,
        theirs,
        human,
        before,
    } in cases
    {
        let options = sitting.host.control().human_choices(&sitting.rules.session);
        assert!(
            options.iter().any(|choice| choice.id.starts_with(human)),
            "{list}: {options:?}"
        );
        let pass = options
            .iter()
            .find(|choice| choice.id == PASS_BEFORE)
            .unwrap_or_else(|| panic!("{list}: his pass in {options:?}"));
        assert_eq!(pass.label, format!("Pass before {before}"), "{list}");

        let revision = sitting.revision();
        let held = sitting.choose(&partner, theirs);
        assert_eq!(held["status"], "held", "{list}: {held}");
        assert_eq!(sitting.revision(), revision, "{list}");
        assert_eq!(sitting.human(PASS_BEFORE), HumanChoice::Ready, "{list}");
        assert_eq!(sitting.revision(), revision + 1, "{list}: applied");
        assert_eq!(
            sitting.rules.attributed.last(),
            Some(&(theirs.to_owned(), decider)),
            "{list}"
        );
    }
}

/// #218, one source for the protocol's rules: the partner instructions hold them.
/// Every hint a view gives, each shared decision's `how` and the `how` of the
/// passes a choice waits for, is one short line: it names the next step, and who is
/// awaited when it is about others' passes, then the section of the instructions
/// that holds the rules.
#[test]
fn every_hint_is_one_short_line_that_points_to_the_partner_instructions() {
    const INSTRUCTIONS: &str = "docs/agents/partner-instructions.md";
    const LONGEST_HINT: usize = 240;
    let instructions = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(INSTRUCTIONS),
    )
    .unwrap();
    let observe = |sitting: &mut Sitting, partner: &str| -> Value {
        sitting.ask(json!({"op": "observe", "partner": partner}))["view"].clone()
    };
    let shared_how = |view: &Value, matches: &dyn Fn(&Value) -> bool| -> Value {
        view["shared"]
            .as_array()
            .and_then(|shared| shared.iter().find(|shared| matches(shared)))
            .unwrap_or_else(|| panic!("No such shared decision: {view}"))["how"]
            .clone()
    };
    let plain_window = |shared: &Value| {
        shared["kind"] == "window"
            && shared["before_action_of"].is_null()
            && shared["before_decision_of"].is_null()
    };
    let mut hints: Vec<(&str, Value, &[&str])> = Vec::new();

    let (session, _, _) = tonys_commitment_window();
    let mut sitting = Sitting::new(session, &[Patrice]);
    let partner = sitting.join("patrice");
    let view = observe(&mut sitting, &partner);
    let how = shared_how(&view, &|shared| shared["kind"] == "commitment");
    hints.push(("a commitment", how, &[]));

    let mut session = turn(Tony);
    session.asset_for_test(Patrice, "06016");
    session.hand_for_test(Jacqueline, "04199");
    choose(&mut session, "action:ordinary:investigate");
    let mut sitting = Sitting::new(session, &[Patrice]);
    let partner = sitting.join("patrice");
    let view = observe(&mut sitting, &partner);
    hints.push(("a window", shared_how(&view, &plain_window), &[]));

    let mut session = turn(Tony);
    session.asset_for_test(Patrice, "06016");
    let mut sitting = Sitting::new(session, &[Patrice]);
    let partner = sitting.join("patrice");
    let view = observe(&mut sitting, &partner);
    let how = shared_how(&view, &|shared| shared["before_action_of"] == "Tony Morgan");
    hints.push((
        "the window before another player's action",
        how,
        &["Tony Morgan"],
    ));

    let (mut sitting, partner) = at_tonys_token_reveal(tonys_empty_handed_turn(STUDY), Jacqueline);
    let view = observe(&mut sitting, &partner);
    let how = shared_how(&view, &|shared| {
        shared["before_decision_of"] == "Tony Morgan"
    });
    hints.push((
        "an option in another player's decision",
        how,
        &["Tony Morgan"],
    ));

    let mut session = turn(Tony);
    session.place_for_test(Tony, 4, "01111");
    session.place_for_test(Patrice, 2, "01111");
    session.place_for_test(Jacqueline, 0, "01111");
    let mut sitting = Sitting::new(session, &[Patrice]);
    let partner = sitting.join("patrice");
    let proposed = sitting.choose(&partner, "act:pay:0:1:0");
    let how = shared_how(&proposed["view"], &|shared| {
        shared["kind"] == "clue_payment"
    });
    hints.push(("a clue payment in a turn", how, &[]));

    let session =
        Session::with_hostile_fixture(crate::gathering::HostileFixture::GatheringRoundEnd);
    let mut sitting = Sitting::new(session, &[Patrice]);
    let partner = sitting.join("patrice");
    let view = observe(&mut sitting, &partner);
    let how = shared_how(&view, &|shared| shared["kind"] == "clue_payment");
    hints.push(("a clue payment at round end", how, &[]));

    let (mut sitting, partner) = tonys_partner_before_the_humans_violin();
    let view = observe(&mut sitting, &partner);
    let how = view["decision"]["waits_for_passes"]["how"].clone();
    hints.push(("passes before its own action", how, &["Patrice Hathaway"]));

    let (mut sitting, partner) = tonys_partner_at_his_token_reveal();
    let view = observe(&mut sitting, &partner);
    let how = view["decision"]["waits_for_passes"]["how"].clone();
    hints.push(("passes before its own reveal", how, &["Jacqueline Fine"]));

    let pointer = " in the partner instructions.";
    for (situation, how, awaited) in hints {
        let how = how
            .as_str()
            .unwrap_or_else(|| panic!("{situation}: no hint"));
        assert!(
            !how.contains('\n') && how.chars().count() <= LONGEST_HINT,
            "{situation}: one short line, not the rules: {how}"
        );
        let section = how
            .strip_suffix(pointer)
            .and_then(|start| start.rsplit_once("See "))
            .map(|(_, section)| section)
            .unwrap_or_else(|| panic!("{situation}: ends with the rules' section: {how}"));
        assert!(
            instructions.lines().any(|line| line.starts_with('#')
                && line.trim_start_matches('#').trim() == section),
            "{situation}: {INSTRUCTIONS} has a section {section}"
        );
        for name in awaited {
            assert!(how.contains(name), "{situation}: names {name}: {how}");
        }
    }
}

/// F1 with Take over (play contract: Take over returns an investigator at once): the
/// human's choice held for Patrice's partner's pass is applied once the human takes
/// Patrice over, since no other player then holds a fast option.
#[test]
fn taking_over_the_only_other_player_with_a_fast_option_applies_the_held_choice() {
    let mut session = turn(Tony);
    session.asset_for_test(Patrice, "06016");
    let mut sitting = Sitting::new(session, &[Patrice]);
    sitting.join("patrice");
    let revision = sitting.revision();
    assert_eq!(
        sitting.human("action:ordinary:resource"),
        HumanChoice::Ready
    );
    assert_eq!(sitting.revision(), revision);
    sitting.hand(Patrice, false);
    sitting.poll();
    assert_eq!(sitting.revision(), revision + 1);
    assert_eq!(
        sitting.rules.attributed.last(),
        Some(&("action:ordinary:resource".to_owned(), Tony))
    );
}

/// Cuba Libre #201, correction 23: a wait held for news that then went untold, since
/// another answer showed it, cannot tell a decision already told.
#[test]
fn a_partner_whose_wait_was_for_news_it_then_saw_is_silent() {
    let mut session = turn(Tony);
    session.asset_for_test(Patrice, "06016");
    session.place_for_test(Tony, 4, "01111");
    session.place_for_test(Patrice, 2, "01111");
    let mut sitting = Sitting::new(session, &[Patrice]);
    let partner = sitting.join("patrice");
    assert_eq!(sitting.human("act:pay:4:0:0"), HumanChoice::Ready);
    // Other news whose view shows the decision tells it as well.
    let told = sitting.wait(&partner);
    let told = sitting.take(told).expect("He proposed");
    assert_eq!(told["status"], "shared", "{told}");
    assert_eq!(told["view"]["decision"]["yours"], true, "{told}");
    sitting.ask(json!({"op": "observe", "partner": partner}));
    let refused = sitting.wait(&partner);
    assert_eq!(sitting.take(refused).unwrap()["status"], "refused");
    // He proposes another part while the table presents, so her wait is held for the news.
    sitting.rules.settled = false;
    assert_eq!(sitting.human("act:pay:3:0:0"), HumanChoice::Ready);
    let waiting = sitting.wait(&partner);
    assert!(sitting.take(waiting).is_none());
    sitting.ask(json!({"op": "observe", "partner": partner}));
    sitting.rules.settled = true;
    sitting.poll();
    assert!(sitting.take(waiting).is_none(), "The news is gone");
    sitting.now += Duration::from_secs(150);
    let silence = sitting
        .host
        .silence(Patrice, Some(sitting.revision()), sitting.now);
    assert_eq!(silence, Some(Duration::from_secs(150)));
}
