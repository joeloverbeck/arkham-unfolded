//! Seam: agent partners at the table host that runs without a graphics card (#205).
//! The human acts through the production controls (the menu's buttons, Take over);
//! a partner acts as one would, over the real socket. Expectations come from ticket
//! #205 and the presentation contract's "Agent partners and table talk".

use super::super::tests::{button_with_label, finish_presentation, host, rendered_text};
use super::*;
use crate::gathering::Investigator::{Jacqueline, Patrice, Tony};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::Shutdown,
    os::unix::{
        fs::{FileTypeExt, PermissionsExt},
        net::UnixStream,
    },
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
};
use unfolded_agent_players::client;

struct Partnered {
    app: App,
    socket: PathBuf,
    save: PathBuf,
    wakes: Arc<AtomicUsize>,
    _directory: tempfile::TempDir,
}

/// A table whose lead is Jacqueline (mulligans then go Jacqueline, Tony, Patrice),
/// with `partners` handed to partners through the menu, and partners enabled.
fn partnered(partners: &[Investigator]) -> Partnered {
    let directory = tempfile::tempdir().unwrap();
    let save = directory.path().join("partners.session.json");
    let socket = directory.path().join("partners.sock");
    let mut app = host(save.clone());
    let wakes = Arc::new(AtomicUsize::new(0));
    let counted = wakes.clone();
    let places = Places::of(directory.path());
    for (folder, file) in [
        (&places.claude_code, "CLAUDE.md"),
        (&places.codex, "AGENTS.md"),
    ] {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join(file), places.instructions()).unwrap();
    }
    app.insert_resource(PartnerSocket(socket.clone()))
        .insert_resource(PartnerData(directory.path().to_owned()))
        .insert_resource(PartnerWaker(Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        })));
    choose(&mut app, "lead:jacqueline");
    finish_presentation(&mut app);
    press(&mut app, "Menu");
    press(&mut app, "Agent partners");
    for who in partners {
        press(&mut app, &format!("{}: you play", who.name()));
    }
    press(&mut app, "Enable agent partners");
    Partnered {
        app,
        socket,
        save,
        wakes,
        _directory: directory,
    }
}

fn press(app: &mut App, label: &str) {
    let entity = button_with_label(app, label).unwrap_or_else(|| {
        panic!("No button {label}:\n{}", rendered_text(app));
    });
    app.world_mut().trigger(Activate { entity });
    app.update();
}

/// The human's choice through the decision display's commit action.
fn choose(app: &mut App, id: &str) {
    let table = app.world().resource::<Table>();
    let action = Action::Choose(table.epoch, table.view().revision, id.into());
    app.world_mut().resource_mut::<Actions>().0.push(action);
    app.update();
}

/// The choices the table's controls offer the human.
fn offered(app: &mut App) -> Vec<String> {
    let world = app.world_mut();
    world
        .query::<&ChoiceControl>()
        .iter(world)
        .map(|control| control.0.clone())
        .collect()
}

/// Run frames, advancing the presentation clock, until `done`.
fn pump(app: &mut App, done: impl Fn() -> bool) {
    for _ in 0..1_000 {
        if done() {
            return;
        }
        app.world_mut()
            .resource_mut::<PresentationTime>()
            .advance_by(Duration::from_millis(50));
        app.update();
        thread::sleep(Duration::from_millis(2));
    }
    panic!("The table never answered");
}

/// A partner connection sending `requests`, then reading every answer.
pub(in crate::gathering_tabletop) fn connect(
    socket: &Path,
    requests: &[Value],
) -> JoinHandle<Vec<Value>> {
    let socket = socket.to_owned();
    let lines: Vec<String> = requests.iter().map(Value::to_string).collect();
    thread::spawn(move || {
        let stream = UnixStream::connect(&socket).expect("The partner socket answers");
        let mut writer = &stream;
        for line in &lines {
            writeln!(writer, "{line}").unwrap();
        }
        stream.shutdown(Shutdown::Write).unwrap();
        BufReader::new(&stream)
            .lines()
            .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
            .collect()
    })
}

fn exchange(app: &mut App, socket: &Path, requests: &[Value]) -> Vec<Value> {
    let client = connect(socket, requests);
    pump(app, || client.is_finished());
    client.join().unwrap()
}

/// A join that names one investigator.
fn joining(who: Investigator) -> Value {
    json!({"op": "join", "investigators": [who]})
}

fn join(partnered: &mut Partnered, who: Investigator) -> String {
    let joined = exchange(&mut partnered.app, &partnered.socket, &[joining(who)]);
    assert_eq!(joined[0]["status"], "joined", "{}", joined[0]);
    joined[0]["partner"].as_str().unwrap().to_owned()
}

/// Ticket #205, The socket: it exists only while partners are enabled, only its
/// owner can reach it, several connections are served at once while a wait is
/// held, and each request wakes the frame loop.
#[test]
fn the_socket_lives_only_while_partners_are_enabled_and_serves_several_partners_at_once() {
    let mut partnered = partnered(&[Patrice, Jacqueline]);
    let socket = partnered.socket.clone();
    let file = fs::symlink_metadata(&socket).expect("Enabling partners opens the socket");
    assert!(file.file_type().is_socket());
    assert_eq!(file.permissions().mode() & 0o777, 0o600);
    let shown = rendered_text(&mut partnered.app);
    assert!(
        shown.contains(&line(&socket)),
        "The menu shows the line: {shown}"
    );

    let first = exchange(&mut partnered.app, &socket, &[joining(Patrice)]);
    let patrices = first[0]["partner"].as_str().unwrap().to_owned();
    let waiting = connect(
        &socket,
        &[json!({"op": "wait", "partner": patrices, "timeout_seconds": 60})],
    );
    let wakes = partnered.wakes.load(Ordering::SeqCst);
    // A second partner is served while the first one's wait is held.
    let second = exchange(&mut partnered.app, &socket, &[joining(Jacqueline)]);
    assert_eq!(second[0]["status"], "joined", "{}", second[0]);
    assert_eq!(second[0]["investigator"], "jacqueline", "{}", second[0]);
    assert!(!waiting.is_finished(), "Nothing concerns Patrice yet");
    assert!(
        partnered.wakes.load(Ordering::SeqCst) > wakes,
        "A request wakes the frame loop"
    );

    press(&mut partnered.app, "Turn agent partners off");
    pump(&mut partnered.app, || waiting.is_finished());
    let ended = waiting.join().unwrap();
    assert_eq!(ended[0]["status"], "closed", "{}", ended[0]);
    assert!(
        fs::symlink_metadata(&socket).is_err(),
        "Turning partners off removes the socket"
    );
    assert!(
        partnered
            .app
            .world()
            .resource::<Table>()
            .presentation
            .control()
            .solo()
    );
}

/// Ticket #211 with Cuba Libre #202, the pasted line: it points to the instructions in
/// each tool's partner folder, outside the checkout, and gives the table's socket, and it
/// names no investigator and no human player (play contract, Agent partners). #306: it
/// names each tool's folder by its full path, so no session starts in the folder that
/// holds both.
#[test]
fn the_pasted_line_points_to_the_partner_folders_and_names_no_player() {
    let line = line(Path::new("/run/partners-elsewhere.sock"));
    let places = Places::of(&crate::partner_folders::data().unwrap());
    let claude_code = format!("in Claude Code in {} ", places.claude_code.display());
    let codex = format!("in Codex in {}:", places.codex.display());
    assert!(line.contains(&claude_code), "{line}");
    assert!(line.contains(&codex), "{line}");
    assert!(line.contains("/arkham-unfolded/partner/codex:"), "{line}");
    assert!(!line.contains(env!("CARGO_MANIFEST_DIR")), "{line}");
    assert!(
        line.contains("with `--socket /run/partners-elsewhere.sock` on every command"),
        "{line}"
    );
    // #295: one line pasted per investigator.
    assert!(line.contains("one session per investigator"), "{line}");
    let words: Vec<String> = line
        .split(|character: char| !character.is_alphanumeric())
        .map(str::to_lowercase)
        .collect();
    let investigators = Investigator::ALL
        .into_iter()
        .flat_map(|who| who.name().split(' ').chain([who.id()]));
    for named in investigators.chain(["i", "me", "my", "human", "joel", "owner"]) {
        assert!(
            !words.contains(&named.to_lowercase()),
            "The line names {named}: {line}"
        );
    }
}

/// Ticket #205: the human's controls offer only options of investigators the
/// human controls; while a partner decides, its portrait and the decision display
/// say so by name and offer Take over; a decision with no partner holding it waits,
/// marked.
#[test]
fn the_humans_controls_hold_only_the_humans_options_and_a_cue_names_the_deciding_partner() {
    let mut partnered = partnered(&[Patrice]);
    let app = &mut partnered.app;
    choose(app, "confirm-mulligan"); // Jacqueline
    finish_presentation(app);
    choose(app, "confirm-mulligan"); // Tony
    finish_presentation(app);
    // Patrice's mulligan, with no partner yet.
    assert!(
        offered(app)
            .iter()
            .all(|id| id != "confirm-mulligan" && !id.starts_with("mulligan:")),
        "{:?}",
        offered(app)
    );
    let shown = rendered_text(app);
    assert!(
        shown.contains("Patrice Hathaway: waiting for a partner to join"),
        "{shown}"
    );
    assert!(shown.contains("AWAITING PARTNER"), "{shown}");
    assert!(button_with_label(app, "Take over Patrice Hathaway").is_some());
    // The human's own click on her option is refused as well.
    let revision = app.world().resource::<Table>().view().revision;
    choose(app, "confirm-mulligan");
    assert_eq!(app.world().resource::<Table>().session.revision(), revision);

    let partner = join(&mut partnered, Patrice);
    let app = &mut partnered.app;
    app.update();
    let shown = rendered_text(app);
    assert!(
        shown.contains("Patrice Hathaway: partner thinking"),
        "{shown}"
    );
    assert!(
        shown.contains("PARTNER") && shown.contains("THINKING"),
        "{shown}"
    );
    assert!(offered(app).iter().all(|id| id != "confirm-mulligan"));
    let _ = partner;
}

/// Ticket #205, Choosing: a partner's choice is applied only once the table has
/// settled, commits and autosaves through the human's commit path, leaves the
/// camera where it was, and the action history attributes it to Patrice. Cuba Libre
/// #201: it is answered at once, and one that then waits is not.
#[test]
fn a_partners_choice_waits_for_the_table_to_settle_and_commits_like_a_click() {
    let mut partnered = partnered(&[Patrice]);
    let partner = join(&mut partnered, Patrice);
    let app = &mut partnered.app;
    choose(app, "confirm-mulligan"); // Jacqueline
    finish_presentation(app);
    choose(app, "confirm-mulligan"); // Tony
    finish_presentation(app);
    // The human reads the action history: a dialog the table waits behind.
    app.world_mut()
        .resource_mut::<Actions>()
        .0
        .push(Action::History);
    app.update();
    let revision = app.world().resource::<Table>().session.revision();
    let camera = app.world().resource::<Orbit>().pose();
    let answered = exchange(
        app,
        &partnered.socket,
        &[
            json!({"op": "choose", "partner": partner, "revision": revision, "id": "confirm-mulligan"}),
        ],
    );
    assert_eq!(answered[0]["status"], "settling", "{}", answered[0]);
    // Chosen again in the second form, it replaces the first and waits.
    let chosen = connect(
        &partnered.socket,
        &[
            json!({"op": "choose", "partner": partner, "revision": revision, "id": "confirm-mulligan", "wait": true}),
        ],
    );
    for _ in 0..20 {
        app.update();
        thread::sleep(Duration::from_millis(5));
    }
    assert!(!chosen.is_finished());
    assert_eq!(
        app.world().resource::<Table>().session.revision(),
        revision,
        "Held while the human reads"
    );
    app.world_mut()
        .resource_mut::<Actions>()
        .0
        .push(Action::Close);
    pump(app, || chosen.is_finished());
    let answer = chosen.join().unwrap();
    assert_eq!(answer[0]["status"], "group_choice", "{}", answer[0]);
    assert_eq!(answer[0]["choice"]["status"], "chosen", "{}", answer[0]);
    assert_eq!(
        app.world().resource::<Table>().session.revision(),
        revision + 1
    );
    let saved = continuity::load_session(&partnered.save).unwrap();
    assert_eq!(saved.revision(), revision + 1, "Autosaved");
    assert_eq!(
        app.world().resource::<Orbit>().pose(),
        camera,
        "A partner's decision does not move the camera"
    );
    finish_presentation(app);
    // The table settles after the partner's decision: its controls are not
    // rebuilt under the human's pointer frame after frame (found by the seat run).
    let control = button_with_label(app, "Overview").expect("The rail");
    app.update();
    app.update();
    assert_eq!(button_with_label(app, "Overview"), Some(control));
    app.world_mut()
        .resource_mut::<Actions>()
        .0
        .push(Action::History);
    app.update();
    let shown = rendered_text(app);
    assert!(
        shown.contains("Patrice Hathaway: Keep this opening hand"),
        "{shown}"
    );
}

/// Ticket #205, Recovery: Take over in the middle of a partner's decision returns
/// Patrice to the human at once. Her session is told so at once, through the wait it
/// holds, and whatever it asks afterwards is answered the same and changes nothing
/// (#295).
#[test]
fn take_over_returns_the_decision_to_the_human_and_ends_the_partners_session() {
    let mut partnered = partnered(&[Patrice]);
    let partner = join(&mut partnered, Patrice);
    let app = &mut partnered.app;
    choose(app, "confirm-mulligan");
    finish_presentation(app);
    choose(app, "confirm-mulligan");
    finish_presentation(app);
    let revision = app.world().resource::<Table>().session.revision();
    let waiting = connect(
        &partnered.socket,
        &[json!({"op": "wait", "partner": partner, "listen": true, "timeout_seconds": 60})],
    );
    for _ in 0..1_000 {
        app.update();
        let host = &app.world().resource::<Partners>().host;
        // Zero once its wait is held.
        if host.silence(Patrice, None, Instant::now()) == Some(Duration::ZERO) {
            break;
        }
        thread::sleep(Duration::from_millis(2));
    }
    assert!(
        !waiting.is_finished(),
        "It listens, and nothing concerns it"
    );
    press(app, "Take over Patrice Hathaway");
    assert!(
        offered(app).iter().any(|id| id == "confirm-mulligan"),
        "{:?}",
        offered(app)
    );
    assert!(!rendered_text(app).contains("partner thinking"));
    pump(app, || waiting.is_finished());
    let after = exchange(
        app,
        &partnered.socket,
        &[
            json!({"op": "choose", "partner": partner, "revision": revision, "id": "confirm-mulligan"}),
            // The connection stays usable.
            json!({"op": "observe", "partner": partner}),
        ],
    );
    for told in waiting.join().unwrap().into_iter().chain(after) {
        assert_eq!(told["status"], "closed", "{told}");
        assert!(
            told["reason"]
                .as_str()
                .unwrap()
                .contains("The table took Patrice Hathaway over"),
            "{told}"
        );
    }
    assert_eq!(app.world().resource::<Table>().session.revision(), revision);
}

/// A partner's choice over the socket, applied once the table settles.
fn partner_chooses(partnered: &mut Partnered, partner: &str, id: &str) {
    let revision = partnered.app.world().resource::<Table>().session.revision();
    let answer = exchange(
        &mut partnered.app,
        &partnered.socket,
        &[json!({"op": "choose", "partner": partner, "revision": revision, "id": id})],
    );
    assert_eq!(answer[0]["status"], "chosen", "{id}: {}", answer[0]);
    settle(&mut partnered.app);
}

/// Finish the presentation, continuing every story reading as the human would.
fn settle(app: &mut App) {
    loop {
        finish_presentation(app);
        if app
            .world()
            .resource::<Table>()
            .presentation
            .story()
            .is_none()
        {
            return;
        }
        app.world_mut()
            .resource_mut::<Actions>()
            .0
            .push(Action::ContinueStory);
        app.update();
    }
}

/// The choice control holding keyboard focus, if any.
fn focused_choice(app: &App) -> Option<String> {
    let world = app.world();
    let focus = world.resource::<InputFocus>().get()?;
    world
        .get::<ChoiceControl>(focus)
        .map(|control| control.0.clone())
}

/// Ticket #207: with a partner playing the lead, the human's controls do not offer
/// the group choice of who takes the next turn, and the lead's portrait shows its
/// partner deciding. Undo is offered to the human only for the human's own latest
/// decision, and does not take keyboard focus while a partner decides.
#[test]
fn the_humans_controls_leave_a_partner_leads_group_choice_and_its_undo_to_that_partner() {
    let mut partnered = partnered(&[Jacqueline]);
    // An open menu holds the table's presentation, and with it a partner's choice.
    press(&mut partnered.app, "Close menu");
    let partner = join(&mut partnered, Jacqueline);
    partner_chooses(&mut partnered, &partner, "confirm-mulligan"); // Jacqueline
    let app = &mut partnered.app;
    choose(app, "confirm-mulligan"); // Tony
    settle(app);
    choose(app, "confirm-mulligan"); // Patrice
    settle(app);
    let listed = app.world().resource::<Table>().session.observe().choices;
    assert!(listed.iter().any(|choice| choice.id == "turn:tony"));
    assert!(
        offered(app).iter().all(|id| !id.starts_with("turn:")),
        "{:?}",
        offered(app)
    );
    let shown = rendered_text(app);
    assert!(
        shown.contains("Jacqueline Fine: partner thinking"),
        "{shown}"
    );

    partner_chooses(&mut partnered, &partner, "turn:tony");
    let app = &mut partnered.app;
    let listed = app.world().resource::<Table>().session.observe().choices;
    assert!(
        listed.iter().any(|choice| choice.id == "undo"),
        "The partner's group choice can be undone"
    );
    assert!(
        !offered(app).iter().any(|id| id == "undo"),
        "Not by the human"
    );
    assert!(offered(app).iter().any(|id| id == "turn:end"));
    // The human's own latest decision is the human's to undo.
    choose(app, "action:ordinary:resource");
    settle(app);
    assert!(offered(app).iter().any(|id| id == "undo"));
    choose(app, "turn:end");
    settle(app);
    assert!(
        rendered_text(app).contains("Jacqueline Fine: partner thinking"),
        "The lead's partner chooses the next turn"
    );
    assert!(offered(app).iter().any(|id| id == "undo"));
    assert_ne!(focused_choice(app).as_deref(), Some("undo"));
}

/// Ticket #207, Joel as lead: with a partner playing another investigator, the
/// human playing the lead receives the next-turn group choice at the table as
/// before, and Undo of that partner's decision is not the human's.
#[test]
fn the_human_playing_the_lead_keeps_the_group_choice_at_the_table() {
    let mut partnered = partnered(&[Patrice]);
    press(&mut partnered.app, "Close menu");
    let partner = join(&mut partnered, Patrice);
    let app = &mut partnered.app;
    choose(app, "confirm-mulligan"); // Jacqueline
    settle(app);
    choose(app, "confirm-mulligan"); // Tony
    settle(app);
    partner_chooses(&mut partnered, &partner, "confirm-mulligan"); // Patrice
    let app = &mut partnered.app;
    let table = app.world().resource::<Table>();
    let shown: Vec<_> = table.view().choices.into_iter().map(|c| c.id).collect();
    for id in ["turn:tony", "turn:patrice", "turn:jacqueline"] {
        assert!(shown.iter().any(|offer| offer == id), "{shown:?}");
        assert!(table.human_may(id));
    }
    assert!(!rendered_text(app).contains("partner thinking"));

    choose(app, "turn:patrice");
    settle(app);
    partner_chooses(&mut partnered, &partner, "action:ordinary:resource");
    let app = &mut partnered.app;
    assert!(
        app.world()
            .resource::<Table>()
            .session
            .observe()
            .choices
            .iter()
            .any(|choice| choice.id == "undo")
    );
    assert!(!offered(app).iter().any(|id| id == "undo"));
}

/// Ticket #205: leaving the table ends every partner session and its socket.
#[test]
fn leaving_the_table_ends_every_partner_session() {
    let mut partnered = partnered(&[Patrice]);
    let partner = join(&mut partnered, Patrice);
    let waiting = connect(
        &partnered.socket,
        &[json!({"op": "wait", "partner": partner})],
    );
    let app = &mut partnered.app;
    for _ in 0..5 {
        app.update();
        thread::sleep(Duration::from_millis(5));
    }
    app.world_mut()
        .resource_mut::<Actions>()
        .0
        .push(Action::ReturnToSelection);
    pump(app, || waiting.is_finished());
    let ended = waiting.join().unwrap();
    assert_eq!(ended[0]["status"], "closed", "{}", ended[0]);
    assert!(fs::symlink_metadata(&partnered.socket).is_err());
}

/// An encounter card a partner's investigator draws is read at the table as usual.
/// Its Continue only closes the reading for the human: resolving the card is the
/// partner's decision, taken once the table has settled (RR p.24 1.4).
#[test]
fn the_human_continues_a_partners_encounter_reading_without_resolving_it() {
    let directory = tempfile::tempdir().unwrap();
    let session =
        Session::with_hostile_fixture(crate::gathering::HostileFixture::PatriceCancellationVision);
    let table = Table::new(session, directory.path().join("encounter.session.json"));
    let mut app = super::super::tests::host_with_table(table, false);
    app.insert_resource(PartnerSocket(directory.path().join("partners.sock")));
    // The reading is up from the start, so the menu cannot open: the menu's
    // inputs go to the table directly.
    let inputs = &mut app.world_mut().resource_mut::<Table>().partners.inputs;
    inputs.extend([Input::Hand(Patrice), Input::Enable(true)]);
    app.update();
    assert!(
        app.world()
            .resource::<Table>()
            .partners
            .partner_plays(Patrice)
    );
    assert!(
        app.world()
            .resource::<Table>()
            .presentation
            .encounter()
            .current()
            .is_some()
    );
    let revision = app.world().resource::<Table>().session.revision();
    press(&mut app, "Continue");
    let table = app.world().resource::<Table>();
    assert!(
        table.presentation.encounter().current().is_none(),
        "{}",
        table.notice
    );
    assert_eq!(
        table.session.revision(),
        revision,
        "Only the partner resolves it"
    );
    assert!(!table.human_may("revelation:resolve"));
}

/// S1 in an encounter reading. Patrice, handed to partners, drew Vision; the
/// human's Tony is at her location with A Test of Will ("Play when an investigator
/// at your location draws a non-weakness treachery card", 60513), which he may play
/// before her revelation resolves (RR p.24 1.4). The reading offers it and his pass
/// before Patrice's decision; his pass is taken from the reading, which closes, and
/// the decision display shows him passed. Placing the card is not a recorded
/// decision, so this table is never saved and nothing here is committed.
#[test]
fn the_human_passes_on_a_test_of_will_from_a_partners_encounter_reading() {
    let directory = tempfile::tempdir().unwrap();
    let mut session =
        Session::with_hostile_fixture(crate::gathering::HostileFixture::PatriceCancellationVision);
    let drawers = session.observe().play.unwrap().players[Patrice.index()]
        .location
        .clone();
    session.hand_for_test(Tony, "60513");
    session.place_for_test(Tony, 0, &drawers);
    let table = Table::new(session, directory.path().join("encounter.session.json"));
    let mut app = super::super::tests::host_with_table(table, false);
    app.insert_resource(PartnerSocket(directory.path().join("partners.sock")));
    // The reading is up from the start, so the menu cannot open: the menu's
    // inputs go to the table directly.
    let inputs = &mut app.world_mut().resource_mut::<Table>().partners.inputs;
    inputs.extend([Input::Hand(Patrice), Input::Enable(true)]);
    app.update();
    app.update();
    let shown = rendered_text(&mut app);
    assert!(shown.contains("A Test of Will"), "{shown}");
    let pass = "Pass before Patrice Hathaway's decision";
    assert!(button_with_label(&mut app, pass).is_some(), "{shown}");

    let revision = app.world().resource::<Table>().session.revision();
    press(&mut app, pass);
    app.update();
    let table = app.world().resource::<Table>();
    assert!(
        table.presentation.encounter().current().is_none(),
        "His pass closes his reading: {}",
        table.notice
    );
    assert_eq!(table.session.revision(), revision, "Patrice's to resolve");
    assert!(
        table.partners.shared.iter().any(|state| state
            .of(&Controller::Human)
            .is_some_and(|human| human.ready)),
        "{:?}",
        table.partners.shared
    );
}

/// Joel's co-play session 1 (#202, comment 6858608958): Jacqueline, Joel's,
/// investigated, and the table showed Patrice's partner thinking in two player
/// windows with nothing Joel could see she might do. The windows were legal and
/// hers: Patrice's Violin reads "[fast] Choose and discard 1 card from your hand
/// and exhaust Patrice's Violin: Choose an investigator at your location to either
/// gain 1 resource or draw 1 card" (06016). A [fast] ability may be used by its
/// controller in any player window (RR p.3 "Triggered Abilities", p.22), and a
/// player window follows ST.1 and ST.2 (RR p.26 "Skill Test Timing"). The window
/// closes when every player with an option has passed (play contract, Agent
/// partners, Shared decisions), so the table waits on her partner. A thinking cue
/// is there "so that I know why the table is waiting" (#202 story 70). Without
/// partners the table names the window's option ("Available now: ..."); with
/// Patrice handed to a partner it must still say what her partner may use.
///
/// Joel's seed and opening: he mulliganed Premonition away, so Jacqueline holds no
/// fast option in her test's windows; Patrice played her Violin on her turn.
#[test]
fn a_partners_player_window_in_the_humans_test_names_what_the_partner_may_use() {
    let mut session = Session::with_seed(12_374_354_593_772_059_857);
    for id in [
        "lead:jacqueline",
        "mulligan:212",
        "mulligan:210",
        "confirm-mulligan",
        "mulligan:28",
        "confirm-mulligan",
        "confirm-mulligan",
        "turn:patrice",
        "action:ordinary:play:127",
        "turn:end",
        "turn:jacqueline",
        "action:ordinary:investigate",
    ] {
        let revision = session.observe().revision;
        session
            .choose(revision, id)
            .unwrap_or_else(|error| panic!("{id}: {error}"));
    }
    let directory = tempfile::tempdir().unwrap();
    let socket = directory.path().join("partners.sock");
    let table = Table::new(session, directory.path().join("partners.session.json"));
    let mut app = super::super::tests::host_with_table(table, false);
    app.insert_resource(PartnerSocket(socket.clone()));
    finish_presentation(&mut app);
    // The line naming her option; the asset's own label names only the card.
    let names_violin = |text: &str| {
        text.lines()
            .any(|line| line.contains("Patrice Hathaway") && line.contains("Patrice's Violin"))
    };
    let solo = rendered_text(&mut app);
    assert!(names_violin(&solo), "Without partners:\n{solo}");

    press(&mut app, "Menu");
    press(&mut app, "Agent partners");
    press(&mut app, "Patrice Hathaway: you play");
    press(&mut app, "Enable agent partners");
    press(&mut app, "Close menu");
    let joined = exchange(&mut app, &socket, &[joining(Patrice)]);
    assert_eq!(joined[0]["status"], "joined", "{}", joined[0]);
    let partner = joined[0]["partner"].as_str().unwrap();
    // Her partner is woken for the window, and its options are her Violin and Pass.
    let woken = exchange(
        &mut app,
        &socket,
        &[json!({"op": "wait", "partner": partner})],
    );
    assert_eq!(woken[0]["status"], "decision", "{}", woken[0]);
    let options: Vec<&str> = woken[0]["view"]["decision"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|option| option["id"].as_str().unwrap())
        .collect();
    assert!(options.contains(&"window:pass"), "{options:?}");
    assert!(
        options
            .iter()
            .all(|id| *id == "window:pass" || id.starts_with("violin:127:")),
        "{options:?}"
    );
    app.update();
    let shown = rendered_text(&mut app);
    assert!(
        shown.contains("Patrice Hathaway: partner thinking"),
        "{shown}"
    );
    assert!(
        names_violin(&shown),
        "The table waits on Patrice's partner without saying what she may use:\n{shown}"
    );
    // #217: the line reads as English before a card's title as before an option's label.
    let line = "Available to Patrice Hathaway before this window closes: Patrice's Violin";
    assert!(shown.lines().any(|shown| shown == line), "{shown}");
}

/// A table at Tony's commitment window in the Study, where every investigator
/// starts, reached by genuine decisions so it can commit and save: seed 89 deals
/// Patrice her Violin (06016, a wild icon, committable to any test). Patrice is
/// handed to partners. Returns the app, the socket, a card the human's controls
/// offer to commit, and her Violin.
fn shared_commitment(directory: &Path) -> (App, PathBuf, String, u16) {
    let mut session = Session::with_seed(89);
    for id in [
        "lead:jacqueline",
        "confirm-mulligan",
        "confirm-mulligan",
        "confirm-mulligan",
        "turn:tony",
        "action:ordinary:investigate",
    ] {
        session.choose(session.revision(), id).unwrap();
    }
    while session
        .observe()
        .choices
        .iter()
        .any(|choice| choice.id == "window:pass")
    {
        session.choose(session.revision(), "window:pass").unwrap();
    }
    let observation = session.observe();
    let play = observation.play.as_ref().unwrap();
    let violin = play.players[Patrice.index()]
        .hand
        .iter()
        .find(|card| card.code == "06016")
        .expect("Seed 89 deals Patrice her Violin")
        .id;
    let socket = directory.join("partners.sock");
    let table = Table::new(session, directory.join("shared.session.json"));
    let mut app = super::super::tests::host_with_table(table, false);
    app.insert_resource(PartnerSocket(socket.clone()));
    finish_presentation(&mut app);
    press(&mut app, "Menu");
    press(&mut app, "Agent partners");
    press(&mut app, "Patrice Hathaway: you play");
    press(&mut app, "Enable agent partners");
    press(&mut app, "Close menu");
    let humans = app
        .world()
        .resource::<Table>()
        .view()
        .choices
        .into_iter()
        .map(|choice| choice.id)
        .find(|id| id.starts_with("commit:") && id != "commit:confirm")
        .expect("The human has a card to commit");
    (app, socket, humans, violin)
}

fn readable(text: &str) -> String {
    crate::tabletop_support::readable_text(text.into())
}

fn revision(app: &App) -> u64 {
    app.world().resource::<Table>().session.revision()
}

/// The captions of the cards on the table.
fn captions(app: &mut App) -> Vec<String> {
    let world = app.world_mut();
    world
        .query::<(&Text, &motion::CardLabel)>()
        .iter(world)
        .map(|(text, _)| text.0.clone())
        .collect()
}

/// Ticket #208 and the presentation contract ("In a shared decision"): the
/// partner's pending card appears in the Test area, distinct from confirmed
/// commitments; each player's readiness is shown by investigator name; Confirm is
/// the human's readiness and, while it waits, names whose readiness is
/// outstanding; when the partner's change clears it, the control says so; the
/// test goes ahead once both are ready (RR p.26 ST.2).
#[test]
fn a_shared_commitment_shows_the_partners_pending_card_and_confirm_is_the_humans_readiness() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, socket, humans, violin) = shared_commitment(directory.path());
    let joined = exchange(&mut app, &socket, &[joining(Patrice)]);
    let partner = joined[0]["partner"].as_str().unwrap().to_owned();
    assert!(
        !offered(&mut app).contains(&format!("commit:{violin}")),
        "Her card is hers to commit"
    );
    let at = revision(&app);
    let chosen = exchange(
        &mut app,
        &socket,
        &[
            json!({"op": "choose", "partner": partner, "revision": at, "id": format!("commit:{violin}")}),
        ],
    );
    assert_eq!(chosen[0]["status"], "chosen", "{}", chosen[0]);
    finish_presentation(&mut app);
    let pending = captions(&mut app);
    assert!(
        pending
            .iter()
            .any(|caption| caption.contains("Patrice's Violin")
                && caption.contains("Patrice Hathaway: pending")),
        "{pending:?}"
    );
    assert!(
        !pending.iter().any(|caption| caption.contains("commitment")),
        "Nothing is confirmed yet: {pending:?}"
    );
    let shown = rendered_text(&mut app);
    assert!(
        shown.contains("Commitments: Tony Morgan") && shown.contains("Patrice Hathaway deciding"),
        "{shown}"
    );

    // The human's Confirm is his readiness: the test waits, and Confirm names
    // whose readiness is outstanding.
    choose(&mut app, &humans);
    finish_presentation(&mut app);
    let before = revision(&app);
    press(&mut app, "Confirm committed cards");
    assert_eq!(revision(&app), before, "The test waits for her");
    let shown = rendered_text(&mut app);
    assert!(
        button_with_label(
            &mut app,
            &readable("Confirmed · waiting for Patrice Hathaway")
        )
        .is_some(),
        "{shown}"
    );
    assert!(shown.contains(&readable(" ready ·")), "{shown}");
    assert!(shown.contains("Patrice Hathaway deciding"), "{shown}");
    assert!(shown.contains("Decision: Patrice Hathaway"), "{shown}");
    assert!(
        shown.contains("Patrice Hathaway: partner thinking"),
        "{shown}"
    );

    // Her change clears his readiness, and the control says so.
    let at = revision(&app);
    exchange(
        &mut app,
        &socket,
        &[
            json!({"op": "choose", "partner": partner, "revision": at, "id": format!("commit:{violin}")}),
        ],
    );
    finish_presentation(&mut app);
    assert!(
        button_with_label(
            &mut app,
            &readable("Confirm committed cards again · Patrice Hathaway changed it")
        )
        .is_some(),
        "{}",
        rendered_text(&mut app)
    );

    // Both ready on the same cards: the test goes ahead.
    let at = revision(&app);
    let ready = exchange(
        &mut app,
        &socket,
        &[
            json!({"op": "choose", "partner": partner, "revision": at, "id": format!("commit:{violin}")}),
            json!({"op": "ready", "partner": partner, "revision": at + 1}),
        ],
    );
    assert_eq!(ready[1]["status"], "ready", "{}", ready[1]);
    finish_presentation(&mut app);
    press(
        &mut app,
        &readable("Confirm committed cards again · Patrice Hathaway changed it"),
    );
    // The click rebuilt the scene; the next frame finds the table settled.
    app.update();
    finish_presentation(&mut app);
    let test = app
        .world()
        .resource::<Table>()
        .session
        .observe()
        .play
        .unwrap()
        .test
        .unwrap();
    let committed: Vec<u16> = test.committed.iter().map(|card| card.card.id).collect();
    assert!(
        committed.contains(&humans.strip_prefix("commit:").unwrap().parse().unwrap())
            && committed.contains(&violin),
        "{committed:?}"
    );
    let shown = captions(&mut app);
    assert!(
        shown
            .iter()
            .any(|caption| caption.contains("Patrice Hathaway's commitment")),
        "{shown:?}"
    );
}

/// The control directly below `who`'s portrait on the rail, when it is a button.
fn below_portrait(app: &mut App, who: Investigator) -> Option<(Entity, String)> {
    let world = app.world_mut();
    let portrait = world
        .query::<(Entity, &talk::Portrait)>()
        .iter(world)
        .find(|(_, portrait)| portrait.0 == who)
        .map(|(entity, _)| entity)
        .expect("The rail's portrait");
    let rail = world.get::<ChildOf>(portrait)?.parent();
    let children: Vec<Entity> = world.get::<Children>(rail)?.iter().collect();
    let next = *children.get(children.iter().position(|child| *child == portrait)? + 1)?;
    world.get::<Button>(next)?;
    let label = world.get::<AccessibleLabel>(next)?.0.clone();
    Some((next, crate::tabletop_support::readable_text(label)))
}

/// Review fix D1 (spec #202, Table: "The thinking cue and **Take over** on the
/// portrait and in the compact decision display"; presentation contract: while a
/// partner is deciding, its portrait offers Take over). The portrait's marks take
/// no input, so the rail holds a real control under the portrait, and only while
/// that investigator's partner decides.
#[test]
fn a_deciding_partners_portrait_offers_take_over() {
    let mut partnered = partnered(&[Patrice]);
    join(&mut partnered, Patrice);
    let app = &mut partnered.app;
    let take_over = |app: &mut App, who: Investigator| {
        below_portrait(app, who)
            .filter(|(_, label)| *label == format!("Take over {}", who.name()))
            .map(|(entity, _)| entity)
    };
    assert_eq!(
        take_over(app, Patrice),
        None,
        "Jacqueline's mulligan is first"
    );
    choose(app, "confirm-mulligan"); // Jacqueline
    finish_presentation(app);
    choose(app, "confirm-mulligan"); // Tony
    finish_presentation(app);
    assert!(rendered_text(app).contains("Patrice Hathaway: partner thinking"));
    let control = take_over(app, Patrice).expect("Patrice's portrait offers Take over");
    assert_eq!(take_over(app, Investigator::Tony), None);
    assert_eq!(take_over(app, Jacqueline), None);
    app.world_mut().trigger(Activate { entity: control });
    app.update();
    assert!(
        offered(app).iter().any(|id| id == "confirm-mulligan"),
        "{:?}",
        offered(app)
    );
    assert!(!rendered_text(app).contains("partner thinking"));
    assert_eq!(take_over(app, Patrice), None);
}

/// Review fix D3 (story 13; presentation contract: "A stalled or disconnected
/// partner stays shown as such until it returns or is taken over"). A partner
/// that has sent nothing for minutes while its decision waits is marked with
/// those minutes on its portrait and in the decision display, and shows as
/// thinking again once the table hears from it.
#[test]
fn a_silent_partner_is_marked_with_its_minutes_until_it_is_heard_from() {
    let mut partnered = partnered(&[Patrice]);
    let ahead = Arc::new(Mutex::new(Duration::ZERO));
    let clock = ahead.clone();
    partnered
        .app
        .insert_resource(PartnerClock(Arc::new(move || {
            Instant::now() + *clock.lock().unwrap()
        })));
    let partner = join(&mut partnered, Patrice);
    let app = &mut partnered.app;
    choose(app, "confirm-mulligan"); // Jacqueline
    finish_presentation(app);
    choose(app, "confirm-mulligan"); // Tony
    finish_presentation(app);
    assert!(rendered_text(app).contains("Patrice Hathaway: partner thinking"));

    *ahead.lock().unwrap() = Duration::from_secs(150);
    app.update();
    let shown = rendered_text(app);
    assert!(shown.contains("SILENT 2 MIN"), "{shown}");
    assert!(
        shown.contains("Patrice Hathaway: no word from its partner for 2 min"),
        "{shown}"
    );
    assert!(button_with_label(app, "Take over Patrice Hathaway").is_some());

    let observed = exchange(
        app,
        &partnered.socket,
        &[json!({"op": "observe", "partner": partner})],
    );
    assert_eq!(observed[0]["status"], "observed", "{}", observed[0]);
    app.update();
    let shown = rendered_text(app);
    assert!(!shown.contains("SILENT"), "{shown}");
    assert!(
        shown.contains("Patrice Hathaway: partner thinking"),
        "{shown}"
    );
}

/// Jacqueline's turn with Patrice's Violin ready in play (06016: "[fast] ...
/// usable in any player window"), saved as the window saves it, opened at the
/// table with `partners` handed to agent partners and partners enabled through the
/// menu, as `partnered` does, and the menu closed again.
fn violin_in_jacquelines_turn(directory: &Path, partners: &[Investigator]) -> (App, PathBuf) {
    let session = Session::with_hostile_fixture(crate::gathering::HostileFixture::Assets(
        crate::gathering::AssetFixture::RobesOpportunity,
    ));
    opened(session, directory, partners)
}

/// `session` saved as the window saves it, opened at the table with `partners`
/// handed to agent partners and partners enabled through the menu, as
/// `partnered` does, and the menu closed again.
fn opened(session: Session, directory: &Path, partners: &[Investigator]) -> (App, PathBuf) {
    let save = directory.join("turn.session.json");
    continuity::save_session(&save, &session).unwrap();
    let socket = directory.join("partners.sock");
    let mut app = super::super::tests::host_with_table(Table::new(session, save), false);
    app.insert_resource(PartnerSocket(socket.clone()));
    finish_presentation(&mut app);
    if !partners.is_empty() {
        press(&mut app, "Menu");
        press(&mut app, "Agent partners");
        for who in partners {
            press(&mut app, &format!("{}: you play", who.name()));
        }
        press(&mut app, "Enable agent partners");
        // The human closes the menu, as Escape does.
        app.world_mut()
            .resource_mut::<Actions>()
            .0
            .push(Action::Close);
        app.update();
    }
    (app, socket)
}

/// F1, Joel's decision of 2026-11-13 (strict), over the table host. In Jacqueline's
/// partner's turn the human holds Patrice's Violin, usable in the player window
/// before each action (RR p.22, p.24 2.2.1): the decision display names what he may
/// use and offers Pass, and the partner's choice waits until he passes.
#[test]
fn the_human_passes_before_a_partners_action_while_holding_a_fast_option() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, socket) = violin_in_jacquelines_turn(directory.path(), &[Jacqueline]);
    let joined = exchange(&mut app, &socket, &[joining(Jacqueline)]);
    assert_eq!(joined[0]["investigator"], "jacqueline", "{}", joined[0]);
    let partner = joined[0]["partner"].as_str().unwrap().to_owned();
    app.update();
    let shown = rendered_text(&mut app);
    // #217: a heading and then the option, named by its holder.
    let line = readable(
        "Available to you before Jacqueline Fine's action: Patrice Hathaway — Patrice's Violin",
    );
    assert!(shown.lines().any(|shown| shown == line), "{shown}");
    // Review fix G3: his pass is one of the options the partner library gives the
    // table, rendered as any other choice.
    let pass = "Pass before Jacqueline Fine's action";
    assert!(button_with_label(&mut app, pass).is_some(), "{shown}");
    assert!(
        offered(&mut app)
            .iter()
            .any(|id| id == crate::partners::PASS_BEFORE),
        "{:?}",
        offered(&mut app)
    );

    // Review fix G1: the held choice is answered at once, and a wait tells the
    // partner once it is applied.
    let at = revision(&app);
    let held = exchange(
        &mut app,
        &socket,
        &[json!({"op": "choose", "partner": partner, "revision": at, "id": "turn:end"})],
    );
    assert_eq!(held[0]["status"], "held", "{}", held[0]);
    let told = connect(
        &socket,
        &[json!({"op": "wait", "partner": partner, "timeout_seconds": 60})],
    );
    for _ in 0..20 {
        app.update();
        thread::sleep(Duration::from_millis(5));
    }
    assert!(!told.is_finished(), "Held for the human's pass");
    assert_eq!(revision(&app), at);
    press(&mut app, pass);
    pump(&mut app, || told.is_finished());
    let answer = told.join().unwrap();
    assert_eq!(answer[0]["status"], "chosen", "{}", answer[0]);
    assert_eq!(revision(&app), at + 1);
}

/// F1: without partners the human plays every investigator, so no player window
/// waits on anyone: no Pass is offered and the turn's choice commits at once.
#[test]
fn without_partners_a_turns_choice_commits_at_once() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _) = violin_in_jacquelines_turn(directory.path(), &[]);
    let shown = rendered_text(&mut app);
    assert!(
        !shown.contains("Available to you") && !shown.contains("You may use"),
        "{shown}"
    );
    assert!(button_with_label(&mut app, "Pass before Jacqueline Fine's action").is_none());
    let at = revision(&app);
    choose(&mut app, "turn:end");
    assert_eq!(revision(&app), at + 1);
}

/// Jacqueline's turn, Joel's, with Patrice and her Violin handed to a partner that
/// has joined: the partner's identity and the Violin's option for Patrice herself.
fn patrices_partner_in_jacquelines_turn(directory: &Path) -> (App, PathBuf, String, String) {
    let (mut app, socket) = violin_in_jacquelines_turn(directory, &[Patrice]);
    let joined = exchange(&mut app, &socket, &[joining(Patrice)]);
    assert_eq!(joined[0]["investigator"], "patrice", "{}", joined[0]);
    let partner = joined[0]["partner"].as_str().unwrap().to_owned();
    let violin = joined[0]["view"]["decision"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|option| option["id"].as_str())
        .find(|id| id.starts_with("violin:") && id.ends_with(":target:patrice:draw"))
        .unwrap_or_else(|| panic!("Her Violin: {}", joined[0]))
        .to_owned();
    app.update();
    (app, socket, partner, violin)
}

/// Review fix G7 (F1; presentation contract: in the human's own turn, his choice
/// waits, named, until every other player with a fast option has passed). Joel
/// ends Jacqueline's turn while Patrice's partner holds her Violin, usable in the
/// player window before each action (06016; RR p.22, p.24 2.2.1): the decision
/// display names his waiting choice and whose pass is outstanding, and his choice
/// is applied once she passes.
#[test]
fn the_humans_own_turn_choice_is_shown_waiting_until_the_partner_passes() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, socket, partner, _) = patrices_partner_in_jacquelines_turn(directory.path());
    let at = revision(&app);
    choose(&mut app, "turn:end");
    app.update();
    assert_eq!(revision(&app), at, "Held for her pass");
    let shown = rendered_text(&mut app);
    assert!(
        shown.contains("End this investigator's turn: waits for the other players to pass"),
        "{shown}"
    );
    assert!(shown.contains("Patrice Hathaway may act"), "{shown}");

    let passed = exchange(
        &mut app,
        &socket,
        &[
            json!({"op": "choose", "partner": partner, "revision": at, "id": crate::partners::PASS_BEFORE}),
        ],
    );
    assert_eq!(passed[0]["status"], "ready", "{}", passed[0]);
    finish_presentation(&mut app);
    assert_eq!(revision(&app), at + 1, "Applied once she passed");
    assert!(!rendered_text(&mut app).contains("waits for the other players to pass"));
}

/// Review fix G2 (F1: a fast play moves the decision on, so the active player
/// decides again). Joel's held click in his own turn is released when Patrice's
/// partner plays her Violin instead of passing: his decision display says that his
/// choice was not applied because the decision moved on first, and asks him to
/// choose again.
#[test]
fn the_humans_held_choice_released_by_a_fast_play_is_announced() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, socket, partner, violin) = patrices_partner_in_jacquelines_turn(directory.path());
    let at = revision(&app);
    choose(&mut app, "turn:end");
    app.update();
    assert_eq!(revision(&app), at, "Held for her pass");

    let played = exchange(
        &mut app,
        &socket,
        &[json!({"op": "choose", "partner": partner, "revision": at, "id": violin})],
    );
    assert_eq!(played[0]["status"], "chosen", "{}", played[0]);
    finish_presentation(&mut app);
    assert_eq!(revision(&app), at + 1, "Her Violin, not his held choice");
    let shown = rendered_text(&mut app);
    assert!(
        !shown.contains("waits for the other players to pass"),
        "{shown}"
    );
    assert!(
        shown.contains("End this investigator's turn, was not applied: the decision moved on"),
        "{shown}"
    );
    assert!(shown.contains("Choose again"), "{shown}");
    assert!(
        offered(&mut app).iter().any(|id| id == "turn:end"),
        "He decides again: {:?}",
        offered(&mut app)
    );
}

/// Review fix G6 (F1 under the stall policy: a decision that waits on a partner
/// waits, marked, until one joins or the human takes over; nothing is decided for
/// him). Patrice is handed to partners and holds her Violin in Jacqueline's turn,
/// Joel's, but no partner has joined: ending the turn waits for her seat's pass,
/// the decision display names whose pass is outstanding and marks the seat as
/// awaiting a partner, and Take over applies his choice.
#[test]
fn an_unclaimed_seat_with_a_fast_option_holds_the_humans_turn_until_taken_over() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _) = violin_in_jacquelines_turn(directory.path(), &[Patrice]);
    let at = revision(&app);
    choose(&mut app, "turn:end");
    app.update();
    assert_eq!(revision(&app), at, "Held for Patrice's seat");
    let shown = rendered_text(&mut app);
    assert!(
        shown.contains("End this investigator's turn: waits for the other players to pass"),
        "{shown}"
    );
    assert!(shown.contains("Patrice Hathaway may act"), "{shown}");
    assert!(
        shown.contains("Patrice Hathaway: waiting for a partner to join"),
        "{shown}"
    );
    assert!(shown.contains("AWAITING PARTNER"), "{shown}");

    press(&mut app, "Take over Patrice Hathaway");
    // Applied on a frame at which the table has settled from the Take over.
    for _ in 0..5 {
        app.update();
    }
    finish_presentation(&mut app);
    assert_eq!(
        revision(&app),
        at + 1,
        "Applied once no other player holds a fast option"
    );
}

/// Tony's chaos-token reveal as he investigates the Study in his first turn, with
/// Jacqueline as lead and everyone in the Study, where The Gathering's setup places
/// them, every window passed and nothing committed; opened at the table with
/// `partners` handed to agent partners.
fn tonys_reveal(directory: &Path, partners: &[Investigator]) -> (App, PathBuf) {
    let mut session = Session::with_seed(89);
    let step = |session: &mut Session, id: &str| {
        session
            .choose(session.revision(), id)
            .unwrap_or_else(|error| panic!("{id}: {error}"));
    };
    for id in [
        "lead:jacqueline",
        "confirm-mulligan",
        "confirm-mulligan",
        "confirm-mulligan",
        "turn:tony",
    ] {
        step(&mut session, id);
    }
    step(&mut session, "action:ordinary:investigate");
    while let Some(id) = ["window:pass", "test-card:pass", "commit:confirm"]
        .into_iter()
        .find(|id| {
            session
                .observe()
                .choices
                .iter()
                .any(|choice| choice.id == *id)
        })
    {
        step(&mut session, id);
    }
    let listed: Vec<String> = session
        .observe()
        .choices
        .into_iter()
        .map(|choice| choice.id)
        .collect();
    assert!(
        listed.iter().any(|id| id == "test:reveal")
            && listed.iter().any(|id| id == "tokens:jacqueline"),
        "{listed:?}"
    );
    opened(session, directory, partners)
}

/// S1, Joel's co-play session 2 (#202): Jacqueline's reaction showed in his controls
/// for about a second, then Tony's partner's reveal resolved without him. Jacqueline
/// Fine (60401): "[reaction] When an investigator at your location would reveal any
/// number of chaos tokens…", used before the reveal resolves (RR p.3 "Triggered
/// Abilities"; p.21 "When"). Over the table host: the token display names her
/// reaction as what the human may use before Tony's decision and offers Pass; the
/// partner's reveal is held, and it is applied once he presses Pass.
#[test]
fn the_human_passes_on_jacquelines_reaction_before_a_partners_reveal() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, socket) = tonys_reveal(directory.path(), &[Tony]);
    let joined = exchange(&mut app, &socket, &[joining(Tony)]);
    assert_eq!(joined[0]["investigator"], "tony", "{}", joined[0]);
    let partner = joined[0]["partner"].as_str().unwrap().to_owned();
    app.update();
    let shown = rendered_text(&mut app);
    // #217: a heading and then her reaction's own label, named once.
    let line = readable(
        "Available to you before Tony Morgan's decision: Jacqueline Fine — Use Jacqueline — reveal 3 tokens, then cancel",
    );
    assert!(shown.lines().any(|shown| shown == line), "{shown}");
    let pass = "Pass before Tony Morgan's decision";
    assert!(button_with_label(&mut app, pass).is_some(), "{shown}");

    let at = revision(&app);
    let held = exchange(
        &mut app,
        &socket,
        &[json!({"op": "choose", "partner": partner, "revision": at, "id": "test:reveal"})],
    );
    assert_eq!(held[0]["status"], "held", "{}", held[0]);
    let told = connect(
        &socket,
        &[json!({"op": "wait", "partner": partner, "timeout_seconds": 60})],
    );
    for _ in 0..20 {
        app.update();
        thread::sleep(Duration::from_millis(5));
    }
    assert!(!told.is_finished(), "Held for the human's pass");
    assert_eq!(
        revision(&app),
        at,
        "Not revealed while his reaction is open"
    );
    press(&mut app, pass);
    pump(&mut app, || told.is_finished());
    let answer = told.join().unwrap();
    assert_eq!(answer[0]["status"], "chosen", "{}", answer[0]);
    assert_eq!(revision(&app), at + 1);
}

/// S1 both ways, over the table host: the human plays Tony and a partner plays
/// Jacqueline beside him (60401). His reveal waits for her pass: the token display
/// names his waiting choice and her outstanding pass, and his reveal is applied
/// once she passes.
#[test]
fn the_humans_reveal_is_shown_waiting_for_a_partners_jacqueline() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, socket) = tonys_reveal(directory.path(), &[Jacqueline]);
    let joined = exchange(&mut app, &socket, &[joining(Jacqueline)]);
    let partner = joined[0]["partner"].as_str().unwrap().to_owned();
    app.update();
    let at = revision(&app);
    choose(&mut app, "test:reveal");
    app.update();
    assert_eq!(revision(&app), at, "Held for her pass");
    let shown = rendered_text(&mut app);
    assert!(
        shown.contains("Resolve the declared token reveal: waits for the other players to pass"),
        "{shown}"
    );
    assert!(
        shown.contains("Before Tony Morgan's decision: Jacqueline Fine may act"),
        "{shown}"
    );

    let passed = exchange(
        &mut app,
        &socket,
        &[
            json!({"op": "choose", "partner": partner, "revision": at, "id": crate::partners::PASS_BEFORE}),
        ],
    );
    assert_eq!(passed[0]["status"], "ready", "{}", passed[0]);
    for _ in 0..5 {
        app.update();
    }
    assert_eq!(revision(&app), at + 1, "Applied once she passed");
}

/// #217, finding 2: with Tony the human's and Jacqueline a partner's, the token
/// display at Tony's reveal read "Jacqueline Fine may use Use Jacqueline - reveal 3
/// tokens, then cancel before this window closes": a fixed verb before an option
/// label that begins with its own. The line names her reaction once, as the option
/// itself is labelled, after a heading that reads before a card's title too. Her
/// partner keeps the same options, her reaction and the pass before Tony's decision.
#[test]
fn a_partners_reveal_window_names_jacquelines_reaction_once() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, socket) = tonys_reveal(directory.path(), &[Jacqueline]);
    let joined = exchange(&mut app, &socket, &[joining(Jacqueline)]);
    let partner = joined[0]["partner"].as_str().unwrap().to_owned();
    app.update();
    let shown = rendered_text(&mut app);
    let line = readable(
        "Available to Jacqueline Fine before this window closes: Use Jacqueline — reveal 3 tokens, then cancel",
    );
    assert!(shown.lines().any(|shown| shown == line), "{shown}");
    assert_eq!(
        shown.matches("Use Jacqueline").count(),
        1,
        "Her reaction is named once:\n{shown}"
    );
    let woken = exchange(
        &mut app,
        &socket,
        &[json!({"op": "wait", "partner": partner})],
    );
    assert_eq!(woken[0]["status"], "decision", "{}", woken[0]);
    let options: Vec<&str> = woken[0]["view"]["decision"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|option| option["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        options,
        ["tokens:jacqueline", crate::partners::PASS_BEFORE],
        "Her reaction and her pass"
    );
}

mod pacing;

#[test]
fn a_path_something_already_answers_on_is_refused_in_arkhams_own_words() {
    let directory = tempfile::tempdir().unwrap();
    let socket = directory.path().join("partners.sock");
    let _answering = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let refused = open(&socket, None)
        .err()
        .expect("something already answers there");
    assert_eq!(
        refused,
        format!(
            "Cannot listen on {}: something already answers there and was left untouched; turn agent partners off in that game, or quit the agent seat using that path",
            socket.display()
        )
    );
    assert!(
        fs::symlink_metadata(&socket)
            .unwrap()
            .file_type()
            .is_socket()
    );
}

/// #205 and Cuba Libre #201: a seat that runs no frames still answers a wait that asked
/// for a period, with nothing yet, five seconds past it. One that asked for none, and any
/// other request, waits as long as the table holds it.
#[test]
fn a_wait_the_table_never_answers_is_answered_five_seconds_past_the_period_it_asked_for() {
    for (request, seconds) in [
        (
            json!({"op": "wait", "partner": "a1b2", "timeout_seconds": 30, "listen": true}),
            35,
        ),
        (
            json!({"op": "wait", "partner": "a1b2", "timeout_seconds": 9_000}),
            9_005,
        ),
        (
            json!({"op": "choose", "partner": "a1b2", "revision": 1, "id": "undo", "wait": true, "timeout_seconds": 60}),
            65,
        ),
        (
            json!({"op": "ready", "partner": "a1b2", "revision": 1, "wait": true, "timeout_seconds": 60}),
            65,
        ),
        (
            json!({"op": "wait", "partner": "a1b2", "timeout_seconds": u64::MAX}),
            u64::MAX,
        ),
    ] {
        let (within, answer) = PartnerProtocol.unanswered(&request.to_string()).unwrap();
        assert_eq!(within.as_secs(), seconds, "{request}");
        // A submission's names its choice, of which the transport knows no more: the
        // table may never have read it.
        let choice = match request["op"].as_str().unwrap() {
            "choose" => r#""choice":{"id":"undo","status":"unknown"},"#,
            "ready" => r#""choice":{"status":"unknown"},"#,
            _ => "",
        };
        assert_eq!(
            answer,
            format!(
                r#"{{{choice}"mode":"partner","ok":true,"partner":"a1b2","status":"nothing_yet"}}"#
            )
        );
    }
    for request in [
        r#"{"op":"wait","partner":"a1b2"}"#,
        r#"{"op":"choose","partner":"a1b2","wait":true}"#,
        r#"{"op":"choose","partner":"a1b2","timeout_seconds":60}"#,
        "{}",
        "not json",
    ] {
        assert!(PartnerProtocol.unanswered(request).is_none(), "{request}");
    }
    assert_eq!(
        PartnerProtocol.closed(),
        r#"{"mode":"partner","ok":true,"reason":"The table closed.","status":"closed"}"#
    );
}

/// Cuba Libre #201, corrections 11 and 19: a killed wait over the socket ends. Its
/// investigator's silence counts from then, the windowless table counts it
/// as unsettled until it has ended it, and its decision is told to the session's next
/// wait, without a period.
#[test]
fn a_wait_whose_client_was_killed_ends_and_its_decision_reaches_the_next_wait() {
    let mut partnered = partnered(&[Patrice]);
    let ahead = Arc::new(Mutex::new(Duration::ZERO));
    let clock = ahead.clone();
    partnered
        .app
        .insert_resource(PartnerClock(Arc::new(move || {
            Instant::now() + *clock.lock().unwrap()
        })));
    let partner = join(&mut partnered, Patrice);
    let app = &mut partnered.app;
    let killed = UnixStream::connect(&partnered.socket).unwrap();
    writeln!(&killed, "{}", json!({"op": "wait", "partner": partner})).unwrap();
    // A client that only ended its input, as the command does, is served.
    killed.shutdown(Shutdown::Write).unwrap();
    let waits = |app: &App| {
        let partners = app.world().resource::<Partners>();
        partners
            .host
            .silence(Patrice, None, Instant::now() + Duration::from_secs(3600))
            == Some(Duration::ZERO)
    };
    for _ in 0..1_000 {
        app.update();
        if waits(app) {
            break;
        }
        thread::sleep(Duration::from_millis(2));
    }
    assert!(waits(app), "Its wait is held");
    assert!(
        !app.world().resource::<Partners>().due(
            &app.world().resource::<Table>().session,
            (true, true),
            now(app.world()),
        ),
        "Nothing due before the client hangs up"
    );
    let wakes = partnered.wakes.load(Ordering::SeqCst);
    drop(killed);
    assert!(
        app.world().resource::<Partners>().due(
            &app.world().resource::<Table>().session,
            (true, true),
            now(app.world()),
        ),
        "Work for the table, so its windowless run goes on"
    );
    assert_eq!(unsettled(app.world_mut()), Some(Unsettled::PartnerRequest));
    for _ in 0..1_000 {
        if partnered.wakes.load(Ordering::SeqCst) > wakes {
            break;
        }
        thread::sleep(Duration::from_millis(2));
    }
    assert!(
        partnered.wakes.load(Ordering::SeqCst) > wakes,
        "A window's frame comes for it"
    );
    app.update();
    assert!(!waits(app), "Its wait ended");
    choose(app, "confirm-mulligan"); // Jacqueline
    finish_presentation(app);
    choose(app, "confirm-mulligan"); // Tony
    finish_presentation(app);
    assert_eq!(unsettled(app.world_mut()), None, "Nobody is to be told");
    *ahead.lock().unwrap() = Duration::from_secs(150);
    app.update();
    let shown = rendered_text(app);
    assert!(shown.contains("SILENT 2 MIN"), "{shown}");

    let told = exchange(
        app,
        &partnered.socket,
        &[json!({"op": "wait", "partner": partner})],
    );
    assert_eq!(told[0]["status"], "decision", "{}", told[0]);
}

/// Cuba Libre #201: a request refused over the socket leaves the position, the save's
/// bytes, who plays whom and the other session's wait as they were, whether the table is
/// settled or not.
#[test]
fn a_request_refused_over_the_socket_changes_neither_the_table_nor_another_seat() {
    let mut partnered = partnered(&[Patrice, Tony]);
    press(&mut partnered.app, "Close menu");
    let joined = exchange(
        &mut partnered.app,
        &partnered.socket,
        &[json!({"op": "join", "investigators": ["tony"], "session": "CODEX_THREAD_ID=t1"})],
    );
    let tonys = joined[0]["partner"].as_str().unwrap().to_owned();
    let partner = join(&mut partnered, Patrice);
    let app = &mut partnered.app;
    choose(app, "confirm-mulligan"); // Jacqueline
    settle(app);
    partner_chooses(&mut partnered, &tonys, "confirm-mulligan");
    let app = &mut partnered.app;
    settle(app);
    let tonys_wait = connect(
        &partnered.socket,
        &[json!({"op": "wait", "partner": tonys})],
    );
    let before = revision(app);
    let saved = fs::read(&partnered.save).unwrap();
    let observation = app.world().resource::<Table>().session.observe();
    let control = app.world().resource::<Partners>().host.control();
    for dialog in [false, true] {
        if dialog {
            app.world_mut()
                .resource_mut::<Actions>()
                .0
                .push(Action::History);
            app.update();
        }
        let refused = exchange(
            app,
            &partnered.socket,
            &[
                json!({"op": "choose", "partner": tonys, "revision": before, "id": "confirm-mulligan"}),
                json!({"op": "choose", "partner": partner, "revision": before - 1, "id": "confirm-mulligan"}),
                json!({"op": "choose", "partner": partner, "revision": before, "id": "turn:end", "wait": true}),
                json!({"op": "choose", "partner": "0000", "revision": before, "id": "confirm-mulligan"}),
                json!({"op": "ready", "partner": partner, "revision": before, "wait": true}),
                json!({"op": "wait", "partner": "0000"}),
                json!({"op": "join", "investigators": ["tony"]}),
                json!({"op": "join", "investigators": ["jacqueline"]}),
                json!({"op": "join", "investigators": ["patrice"], "partner": tonys}),
                json!({"op": "join", "investigators": ["patrice"], "session": "CODEX_THREAD_ID=t1"}),
            ],
        );
        assert_eq!(refused.len(), 10);
        for answer in &refused {
            assert_eq!(answer["status"], "refused", "{answer}");
        }
        assert_eq!(
            app.world().resource::<Table>().session.observe(),
            observation
        );
        assert_eq!(fs::read(&partnered.save).unwrap(), saved);
        assert_eq!(app.world().resource::<Partners>().host.control(), control);
        assert!(!tonys_wait.is_finished(), "Tony's wait is as it was");
    }
    app.world_mut()
        .resource_mut::<Actions>()
        .0
        .push(Action::Close);
    app.update();
    settle(app);
    assert_eq!(revision(app), before, "Nothing was kept");
    press(app, "Menu");
    press(app, "Turn agent partners off");
    pump(app, || tonys_wait.is_finished());
    assert_eq!(tonys_wait.join().unwrap()[0]["status"], "closed");
}

/// Cuba Libre #201: two joins that reach the table on one frame claim one investigator.
/// One joins; the other is refused, with nothing of the first's changed, and the next
/// investigator is open to it still.
#[test]
fn two_joins_on_one_frame_claim_an_investigator_once() {
    let mut partnered = partnered(&[Patrice, Tony]);
    let wakes = partnered.wakes.load(Ordering::SeqCst);
    let joins: Vec<_> = (0..2)
        .map(|_| connect(&partnered.socket, &[joining(Patrice)]))
        .collect();
    for _ in 0..1_000 {
        if partnered.wakes.load(Ordering::SeqCst) >= wakes + 2 {
            break;
        }
        thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(
        partnered.wakes.load(Ordering::SeqCst),
        wakes + 2,
        "Both have arrived, and no frame has run"
    );
    let app = &mut partnered.app;
    app.update();
    let control = app.world().resource::<Partners>().host.control();
    pump(app, || joins.iter().all(JoinHandle::is_finished));
    let answers: Vec<Value> = joins
        .into_iter()
        .map(|join| join.join().unwrap().remove(0))
        .collect();
    let of = |status: &str| -> Vec<&Value> {
        answers
            .iter()
            .filter(|answer| answer["status"] == status)
            .collect()
    };
    let (joined, refused) = (of("joined"), of("refused"));
    assert_eq!((joined.len(), refused.len()), (1, 1), "{answers:?}");
    let error = refused[0]["error"].as_str().unwrap();
    assert!(error.contains("already played"), "{error}");
    assert!(
        error.contains("Open to partners now: Tony Morgan"),
        "{error}"
    );
    let id = joined[0]["partner"].as_str().unwrap().to_owned();
    assert_eq!(control.controller(Patrice), Controller::Partner(id));
    assert_eq!(control.controller(Tony), Controller::Unclaimed);
    assert_eq!(app.world().resource::<Partners>().host.control(), control);
}

/// Cuba Libre #201: taking an investigator back, over the socket, cancels its session's
/// choice that waits for the table. Its wait says so, and nothing of it is applied once
/// the table settles.
#[test]
fn taking_an_investigator_back_cancels_its_choice_that_waits_for_the_table() {
    let mut partnered = partnered(&[Patrice]);
    let partner = join(&mut partnered, Patrice);
    let app = &mut partnered.app;
    press(app, "Close menu");
    choose(app, "confirm-mulligan"); // Jacqueline
    settle(app);
    choose(app, "confirm-mulligan"); // Tony
    settle(app);
    press(app, "Menu");
    let before = revision(app);
    let saved = fs::read(&partnered.save).unwrap();
    let chosen = exchange(
        app,
        &partnered.socket,
        &[
            json!({"op": "choose", "partner": partner, "revision": before, "id": "confirm-mulligan"}),
        ],
    );
    assert_eq!(chosen[0]["status"], "settling", "{}", chosen[0]);
    let waiting = connect(
        &partnered.socket,
        &[json!({"op": "wait", "partner": partner})],
    );
    for _ in 0..20 {
        app.update();
        thread::sleep(Duration::from_millis(5));
    }
    assert!(!waiting.is_finished());
    press(app, "Patrice Hathaway: a partner plays  /  joined");
    pump(app, || waiting.is_finished());
    let ended = waiting.join().unwrap().remove(0);
    assert_eq!(ended["status"], "closed", "{ended}");
    let reason = ended["reason"].as_str().unwrap();
    assert!(
        reason.contains("Your choice, ") && reason.contains("was not applied"),
        "{reason}"
    );
    press(app, "Close menu");
    settle(app);
    assert_eq!(revision(app), before, "Not applied");
    assert_eq!(fs::read(&partnered.save).unwrap(), saved);
    let control = app.world().resource::<Partners>().host.control();
    assert_eq!(control.controller(Patrice), Controller::Human);
}

/// Cuba Libre #201, correction 23: a partner that listens, without a period, before its
/// own decision is shown thinking for a minute and then silent, until its choice.
#[test]
fn a_partner_that_listens_before_its_decision_is_marked_silent() {
    let mut partnered = partnered(&[Patrice]);
    let ahead = Arc::new(Mutex::new(Duration::ZERO));
    let clock = ahead.clone();
    partnered
        .app
        .insert_resource(PartnerClock(Arc::new(move || {
            Instant::now() + *clock.lock().unwrap()
        })));
    let partner = join(&mut partnered, Patrice);
    let app = &mut partnered.app;
    choose(app, "confirm-mulligan"); // Jacqueline
    finish_presentation(app);
    choose(app, "confirm-mulligan"); // Tony
    finish_presentation(app);
    let listening = connect(
        &partnered.socket,
        &[json!({"op": "wait", "partner": partner, "listen": true})],
    );
    for _ in 0..20 {
        app.update();
        thread::sleep(Duration::from_millis(5));
    }
    assert!(!listening.is_finished());
    let shown = rendered_text(app);
    assert!(
        shown.contains("Patrice Hathaway: partner thinking"),
        "{shown}"
    );
    *ahead.lock().unwrap() = Duration::from_secs(150);
    app.update();
    let shown = rendered_text(app);
    assert!(shown.contains("SILENT 2 MIN"), "{shown}");
    assert!(!listening.is_finished(), "Its wait goes on");
    // Her choice ends the wait, and the silence.
    press(app, "Close menu");
    let revision = revision(app);
    let chosen = exchange(
        app,
        &partnered.socket,
        &[
            json!({"op": "choose", "partner": partner, "revision": revision, "id": "confirm-mulligan"}),
        ],
    );
    assert_eq!(chosen[0]["status"], "chosen", "{}", chosen[0]);
    pump(app, || listening.is_finished());
    assert_eq!(listening.join().unwrap()[0]["status"], "replaced");
    assert!(!rendered_text(app).contains("SILENT"));
}

/// A stand-in for a Codex session that waits as the partner instructions say: one request
/// at a time over the socket, by the shared library's client in this process, each held
/// until the table answers it. Codex calls its model when a command ends and at no other time, so
/// each answer is one wake. Woken with its decision, it makes the next of its choices
/// and waits in that same command; woken by its session's end, it ends its turn.
struct Codex {
    wakes: Arc<Mutex<Vec<Value>>>,
    turn: JoinHandle<()>,
}

impl Codex {
    /// A session whose `choices` are each the first option listed that begins so.
    fn waiting(socket: &Path, partner: &str, choices: &[&'static str]) -> Self {
        let wakes = Arc::new(Mutex::new(Vec::new()));
        let (socket, partner) = (socket.to_owned(), partner.to_owned());
        let (told, choices) = (wakes.clone(), choices.to_vec());
        let turn = thread::spawn(move || {
            let mut choices = choices.into_iter();
            let mut command = json!({"op": "wait", "partner": partner});
            loop {
                let answer = client::request(&socket, &command.to_string(), || Ok::<_, ()>(()));
                let Ok(answer) = answer else { return };
                let mut line = Vec::new();
                answer.write_to(&mut line).unwrap();
                let answer: Value = serde_json::from_slice(&line).unwrap();
                told.lock().unwrap().push(answer.clone());
                if ["closed", "refused"].contains(&answer["status"].as_str().unwrap()) {
                    return;
                }
                let decision = &answer["view"]["decision"];
                command = if decision["yours"] == true {
                    let Some(choice) = choices.next() else {
                        return;
                    };
                    let id = decision["options"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter_map(|option| option["id"].as_str())
                        .find(|id| id.starts_with(choice))
                        .unwrap_or_else(|| panic!("No {choice}: {decision}"));
                    json!({
                        "op": "choose", "partner": partner, "id": id, "wait": true,
                        "revision": answer["view"]["revision"],
                    })
                } else {
                    json!({"op": "wait", "partner": partner})
                };
            }
        });
        Self { wakes, turn }
    }

    /// Each wake so far: its status, and whether its view has the session's decision.
    fn woken(&self) -> Vec<(String, bool)> {
        let wakes = self.wakes.lock().unwrap();
        wakes
            .iter()
            .map(|wake| {
                (
                    wake["status"].as_str().unwrap().to_owned(),
                    wake["view"]["decision"]["yours"] == true,
                )
            })
            .collect()
    }

    /// Run frames until it has been woken `count` times.
    fn pump(&self, app: &mut App, count: usize) {
        for _ in 0..1_000 {
            if self.woken().len() >= count {
                return;
            }
            app.update();
            finish_presentation(app);
            thread::sleep(Duration::from_millis(2));
        }
        panic!("Woken {:?}\n{}", self.woken(), rendered_text(app));
    }

    /// Run frames for a while, in which nothing wakes it.
    fn rests(&self, app: &mut App) {
        let before = self.woken();
        for _ in 0..40 {
            app.update();
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(self.woken(), before);
        assert!(!self.turn.is_finished(), "It waits");
    }
}

/// Cuba Libre #202: one wake for each event, and none while nothing needs the session.
#[test]
fn a_codex_session_is_woken_once_for_each_event_and_by_nothing_else() {
    let mut partnered = partnered(&[Patrice]);
    let partner = join(&mut partnered, Patrice);
    let app = &mut partnered.app;
    let codex = Codex::waiting(
        &partnered.socket,
        &partner,
        &["mulligan:", "confirm-mulligan"],
    );
    codex.rests(app);
    choose(app, "confirm-mulligan"); // Jacqueline
    finish_presentation(app);
    codex.rests(app);
    assert_eq!(codex.woken(), [], "Others' decisions are not its own");

    choose(app, "confirm-mulligan"); // Tony
    finish_presentation(app);
    // Her mulligan. Her choice in it waits while the menu is open, which wakes nobody.
    codex.pump(app, 1);
    codex.rests(app);
    press(app, "Close menu");
    // The decision her choice leaves her; and, once she has confirmed, the group choice
    // that opens: one wake each.
    codex.pump(app, 3);
    let woken = [
        ("decision".to_owned(), true),
        ("decision".to_owned(), true),
        ("group_choice".to_owned(), false),
    ];
    assert_eq!(codex.woken(), woken);
    codex.rests(app);
    assert_eq!(codex.woken(), woken, "And none again");

    press(app, "Menu");
    press(app, "Turn agent partners off");
    codex.pump(app, 4);
    assert_eq!(codex.woken()[3], ("closed".to_owned(), false));
}

/// Cuba Libre #202: a decision that the answer to its own choice told a Codex session wakes
/// it no more. A wait it starts all the same is answered at once, with nothing to tell.
#[test]
fn a_codex_session_is_not_woken_for_what_its_answer_told() {
    let mut partnered = partnered(&[Patrice]);
    let partner = join(&mut partnered, Patrice);
    let app = &mut partnered.app;
    choose(app, "confirm-mulligan"); // Jacqueline
    finish_presentation(app);
    choose(app, "confirm-mulligan"); // Tony
    finish_presentation(app);
    press(app, "Close menu");
    let codex = Codex::waiting(&partnered.socket, &partner, &[]);
    codex.pump(app, 1);
    let decision = codex.wakes.lock().unwrap()[0]["view"].clone();
    let mulligan = decision["decision"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["id"].as_str().unwrap().starts_with("mulligan:"))
        .unwrap();
    let chosen = exchange(
        app,
        &partnered.socket,
        &[json!({
            "op": "choose", "partner": partner, "id": mulligan["id"],
            "revision": decision["revision"],
        })],
    );
    assert_eq!(chosen[0]["status"], "chosen", "{}", chosen[0]);
    assert_eq!(
        chosen[0]["view"]["decision"]["yours"], true,
        "{}",
        chosen[0]
    );
    let again = Codex::waiting(&partnered.socket, &partner, &[]);
    again.pump(app, 1);
    assert_eq!(again.woken(), [("refused".to_owned(), true)]);
}

/// Cuba Libre #202, the end conditions: the session leaves, loses its investigator, or the
/// table closes. Its wait ends with one wake, and nothing of it goes on waiting.
#[test]
fn a_codex_sessions_wait_ends_when_it_leaves_loses_its_investigator_or_the_table_closes() {
    type End = fn(&mut App, &Path, &str);
    let ends: [(&str, End); 3] = [
        ("You left the table", |app, socket, partner| {
            let left = exchange(app, socket, &[json!({"op": "leave", "partner": partner})]);
            assert_eq!(left[0]["status"], "left", "{}", left[0]);
        }),
        ("took Patrice Hathaway over", |app, _, _| {
            press(app, "Patrice Hathaway: a partner plays  /  joined");
        }),
        ("closed", |app, _, _| {
            app.world_mut()
                .resource_mut::<Actions>()
                .0
                .push(Action::ReturnToSelection);
        }),
    ];
    for (why, end) in ends {
        let mut partnered = partnered(&[Patrice]);
        let partner = join(&mut partnered, Patrice);
        let app = &mut partnered.app;
        let codex = Codex::waiting(&partnered.socket, &partner, &[]);
        codex.rests(app);
        end(app, &partnered.socket, &partner);
        pump(app, || codex.turn.is_finished());
        assert_eq!(codex.woken(), [("closed".to_owned(), false)], "{why}");
        let reason = codex.wakes.lock().unwrap()[0]["reason"].clone();
        assert!(reason.as_str().unwrap().contains(why), "{why}: {reason}");
        let held = app.world().resource::<Partners>().host.waits_any();
        assert!(!held, "{why}: the table holds no wait");
    }
}

/// Cuba Libre #202: the menu says so, in place of the line to paste, when the partner
/// folders are absent or hold other instructions than this game's, and gives the line once
/// they hold them, at the latest when agent partners are shown again.
#[test]
fn the_menu_notices_partner_folders_that_are_absent_or_old() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = host(directory.path().join("partners.session.json"));
    app.insert_resource(PartnerSocket(directory.path().join("partners.sock")))
        .insert_resource(PartnerData(directory.path().to_owned()));
    choose(&mut app, "lead:jacqueline");
    finish_presentation(&mut app);
    press(&mut app, "Menu");
    press(&mut app, "Agent partners");
    let client = directory.path().join("client/arkham-partner");
    let held = Places::of(directory.path()).instructions();
    assert!(held.contains(&format!("{} wait PARTNER", client.display())));
    let folders = ["claude-code/CLAUDE.md", "codex/AGENTS.md"];
    let files = folders.map(|file| directory.path().join("partner").join(file));
    let notice = "run scripts/tools partner-folder";
    for (claude_code, codex, noticed) in [
        (None, None, true),
        (Some(held.as_str()), None, true),
        (Some(held.as_str()), Some("An older game's."), true),
        (Some(held.as_str()), Some(held.as_str()), false),
        (Some("An older game's."), Some(held.as_str()), true),
    ] {
        for (file, text) in files.iter().zip([claude_code, codex]) {
            if let Some(text) = text {
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, text).unwrap();
            }
        }
        press(&mut app, "Enable agent partners");
        let line = line(&directory.path().join("partners.sock"));
        let shown = rendered_text(&mut app);
        assert_eq!(shown.contains(notice), noticed, "{shown}");
        assert_eq!(shown.contains(&line), !noticed, "{shown}");
        for file in &files {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, &held).unwrap();
        }
        press(&mut app, "Hide agent partners");
        press(&mut app, "Agent partners");
        let shown = rendered_text(&mut app);
        assert!(shown.contains(&line) && !shown.contains(notice), "{shown}");
        for file in &files {
            fs::remove_file(file).unwrap();
        }
        press(&mut app, "Turn agent partners off");
        assert!(!rendered_text(&mut app).contains(notice));
    }
}
