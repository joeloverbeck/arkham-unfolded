use super::*;
use crate::gathering::DrawSource;
use crate::gathering_tabletop::draws::DURATION;
use bevy::camera::primitives::MeshAabb;

const SHUFFLE_DURATION: f32 = 1.3;

pub(super) fn tick(app: &mut App, seconds: f32) {
    app.world_mut()
        .resource_mut::<PresentationTime>()
        .advance_by(std::time::Duration::from_secs_f32(seconds));
    app.update();
}

pub(super) fn physical(app: &mut App, id: u16) -> Transform {
    let world = app.world_mut();
    let positions = world
        .query::<(&motion::PhysicalCard, &Transform)>()
        .iter(world)
        .filter(|(card, _)| card.0 == id)
        .map(|(_, transform)| *transform)
        .collect::<Vec<_>>();
    assert_eq!(
        positions.len(),
        1,
        "One physical piece represents card {id}"
    );
    positions[0]
}

fn back_rotation(app: &mut App, id: u16) -> Quat {
    let face = physical(app, id);
    let world = app.world_mut();
    let (entity, _) = world
        .query::<(Entity, &motion::PhysicalCard)>()
        .iter(world)
        .find(|(_, card)| card.0 == id)
        .expect("The moving front still owns the physical card");
    assert!(world.get::<Mesh3d>(entity).is_some());
    assert!(world.get::<CardFeedback>(entity).is_some());
    let pickable = world.get::<Pickable>(entity).copied().unwrap_or_default();
    assert!(pickable.is_hoverable && pickable.should_block_lower);
    let [back, _paper] = ["Drawn card back", "Drawn card edge"].map(|part| {
        let (_, transform, pickable, _) = world
            .query::<(&Name, &Transform, &Pickable, &ChildOf)>()
            .iter(world)
            .find(|(name, _, _, parent)| name.as_str() == part && parent.parent() == entity)
            .expect("The moving front owns its reverse and paper");
        assert!(!pickable.is_hoverable && !pickable.should_block_lower);
        *transform
    });
    face.rotation * back.rotation
}

fn deck_surfaces(app: &mut App, source: DrawSource) -> Vec<Visibility> {
    let world = app.world_mut();
    world
        .query::<(&shuffle::DeckSurface, &Visibility)>()
        .iter(world)
        .filter_map(|(surface, visible)| (surface.0 == source).then_some(*visible))
        .collect()
}

fn assert_packet_backs_follow_paper(app: &mut App) {
    let world = app.world_mut();
    let mut packets = world.query_filtered::<
        (&Transform, &Mesh3d, &MeshMaterial3d<StandardMaterial>),
        With<shuffle::Piece>,
    >();
    let meshes = world.resource::<Assets<Mesh>>();
    let materials = world.resource::<Assets<StandardMaterial>>();
    let (backs, bodies): (Vec<_>, Vec<_>) = packets
        .iter(world)
        .partition(|(_, _, material)| materials.get(&material.0).unwrap().unlit);
    assert!(!bodies.is_empty());
    assert_eq!(backs.len(), bodies.len());
    for (body, mesh, _) in bodies {
        let bounds = meshes.get(&mesh.0).unwrap().get_aabb().unwrap();
        let expected = body.translation + Vec3::Y * (bounds.half_extents.y + 0.002);
        assert!(
            backs.iter().any(|(back, _, _)| {
                back.translation.abs_diff_eq(expected, 1e-6)
                    && back.rotation == body.rotation
                    && back.scale == body.scale
            }),
            "The packet paper at {body:?} has its printed back at {expected}"
        );
    }
}

fn advance_to_draw_prompt(app: &mut App, prompt: &str) {
    for _ in 0..100 {
        if app.world().resource::<Table>().view().prompt == prompt {
            return;
        }
        tick(app, 0.1);
    }
    panic!("The committed draw never reached {prompt:?}");
}

#[test]
fn interrupted_draw_keeps_an_anonymous_pile_across_rebuild_and_resumes_before_recycling() {
    let mut session = Session::with_hostile_fixture(crate::gathering::HostileFixture::Draws(
        crate::gathering::DrawFixture::PatriceExhaustion,
    ));
    session
        .choose(session.observe().revision, "result:0")
        .unwrap();
    let before = session.observe();
    let discard = before.play.as_ref().unwrap().players[1].discard.clone();
    assert!(!discard.is_empty());
    let dir = tempfile::tempdir().unwrap();
    let mut app = host_with_table(Table::new(session, dir.path().join("held.json")), false);
    finish_presentation(&mut app);
    for _ in 0..2 {
        assert!(rendered_text(&mut app).contains("Draw in progress"));
        let world = app.world_mut();
        let held: Vec<_> = world
            .query::<(Entity, &Name)>()
            .iter(world)
            .filter(|(_, name)| name.as_str() == "Held face-down draw")
            .map(|(entity, _)| entity)
            .collect();
        assert_eq!(
            held.len(),
            2,
            "One anonymous body and back survive at the pending choice"
        );
        assert!(
            held.iter()
                .all(|entity| world.get::<motion::PhysicalCard>(*entity).is_none())
        );
        world.resource_mut::<Table>().dirty = true;
        app.update();
    }
    for _ in 0..3 {
        activate_choice(&mut app, "harm:damage:investigator");
    }
    activate_choice(&mut app, "harm:confirm");
    for _ in 0..100 {
        if app.world().resource::<Table>().presentation.drawing() {
            break;
        }
        tick(&mut app, 0.1);
    }
    assert!(app.world().resource::<Table>().presentation.drawing());
    let view = app.world().resource::<Table>().view();
    assert_eq!(
        view.play.as_ref().unwrap().players[1].discard,
        discard,
        "The discard remains until the later recycle beat starts"
    );
    assert!(
        view.play.as_ref().unwrap().pending.held_draws.is_empty(),
        "The held card is now the one physical face turning over"
    );

    let source = DrawSource::Investigator(Investigator::Patrice);
    let save = dir.path().join("held.json");
    let committed = std::fs::read(&save).unwrap();
    advance_to_draw_prompt(&mut app, "Return the discard pile to the deck.");
    assert_eq!(deck_surfaces(&mut app, source), [Visibility::Inherited; 2]);
    assert!(
        app.world().resource::<Table>().view().play.unwrap().players[1]
            .discard
            .is_empty()
    );
    tick(&mut app, 0.3);
    assert_packet_backs_follow_paper(&mut app);
    let world = app.world_mut();
    let carried: Vec<_> = world
        .query_filtered::<(&Transform, Option<&motion::PhysicalCard>), With<shuffle::Piece>>()
        .iter(world)
        .collect();
    assert_eq!(carried.len(), 2, "One anonymous body and back are carried");
    assert!(carried.iter().all(|(transform, card)| {
        card.is_none() && transform.translation.y > layout::investigator_deck(1).y + 0.3
    }));

    advance_to_draw_prompt(&mut app, "Shuffle Patrice Hathaway's deck.");
    assert_eq!(deck_surfaces(&mut app, source), [Visibility::Hidden; 2]);
    assert_eq!(
        app.world().resource::<Table>().view().investigators[1].deck_count,
        discard.len()
    );
    tick(&mut app, 1.1);
    assert_eq!(
        app.world().resource::<Table>().view().prompt,
        "Shuffle Patrice Hathaway's deck."
    );
    advance_to_draw_prompt(&mut app, "Patrice Hathaway draws a card.");
    assert_eq!(deck_surfaces(&mut app, source), [Visibility::Inherited; 2]);
    assert_eq!(
        app.world().resource::<Table>().view().investigators[1].deck_count,
        discard.len() - 1
    );
    finish_presentation(&mut app);
    assert!(!rendered_text(&mut app).contains("Draw in progress"));
    assert_eq!(std::fs::read(&save).unwrap(), committed);
}

#[test]
fn shuffle_splits_interleaves_and_settles_before_dealing_and_pauses_in_menu() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shuffle.json");
    let mut app = host(path.clone());
    activate_choice(&mut app, "lead:tony");
    let source = DrawSource::Investigator(Investigator::Tony);
    let saved = std::fs::read(&path).unwrap();
    let packets = |app: &mut App| -> Vec<Transform> {
        app.world_mut()
            .query_filtered::<&Transform, With<shuffle::Piece>>()
            .iter(app.world())
            .copied()
            .collect()
    };
    assert!(
        app.world().resource::<Table>().view().investigators[0]
            .hand
            .is_empty()
    );
    assert!(
        packets(&mut app).len() <= 24,
        "Large decks use bounded anonymous edge groups"
    );
    assert_eq!(deck_surfaces(&mut app, source), [Visibility::Hidden; 2]);
    tick(&mut app, 0.4);
    assert_packet_backs_follow_paper(&mut app);
    let split = packets(&mut app);
    let x = layout::investigator_deck(0).x;
    assert!(split.iter().any(|at| at.translation.x < x - 0.6));
    assert!(split.iter().any(|at| at.translation.x > x + 0.6));
    app.world_mut()
        .resource_mut::<Actions>()
        .0
        .push(Action::Utilities);
    app.update();
    tick(&mut app, 2.);
    assert_eq!(packets(&mut app), split);
    app.world_mut()
        .resource_mut::<Actions>()
        .0
        .push(Action::Dismiss);
    tick(&mut app, 0.4);
    assert!(
        packets(&mut app)
            .iter()
            .all(|at| (at.translation.x - x).abs() < 0.6)
    );
    tick(&mut app, 0.36);
    assert_packet_backs_follow_paper(&mut app);
    assert!(
        packets(&mut app)
            .iter()
            .all(|at| (at.translation.x - x).abs() < 0.001)
    );
    tick(&mut app, 0.15);
    assert_eq!(
        app.world().resource::<Table>().view().investigators[0]
            .hand
            .len(),
        1
    );
    assert!(packets(&mut app).is_empty());
    assert_eq!(deck_surfaces(&mut app, source), [Visibility::Inherited; 2]);
    assert_eq!(std::fs::read(path).unwrap(), saved);
}

fn assert_right_to_left_draw(app: &mut App, id: u16) {
    // card_shape maps the top of either image to -Z and its right edge to +X.
    let back = back_rotation(app, id);
    assert!((back * Vec3::Y).y > 0.99, "The back starts face-up");
    assert!((back * Vec3::NEG_Z).dot(Vec3::NEG_Z) > 0.99);
    assert!((back * Vec3::X).x > 0.99);

    tick(app, DURATION * 0.5);
    let face = physical(app, id).rotation;
    let top = face * Vec3::NEG_Z;
    assert!(
        top.dot(Vec3::NEG_Z) > 0.98,
        "The card turns sideways while its top keeps its heading: {top:?}"
    );
    let back_right = back_rotation(app, id) * Vec3::X;
    assert!(
        back_right.y > 0.9,
        "The back's right edge lifts over toward the left: {back_right:?}"
    );
    assert!((face * Vec3::Y).x > 0.9);

    tick(app, DURATION * 0.5);
    let face = physical(app, id).rotation;
    assert!((face * Vec3::Y).y > 0.99, "The face lands upward");
    assert!((face * Vec3::NEG_Z).dot(Vec3::NEG_Z) > 0.99);
    assert!((face * Vec3::X).x > 0.99);
}

#[test]
fn investigator_draw_flips_right_to_left_with_both_faces_upright() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = host(dir.path().join("sideways-draw.json"));
    activate_choice(&mut app, "lead:tony");
    tick(&mut app, SHUFFLE_DURATION);
    let id = app.world().resource::<Table>().view().investigators[0].hand[0].id;
    assert_right_to_left_draw(&mut app, id);
}

#[test]
fn encounter_draw_flips_right_to_left_with_both_faces_upright() {
    use crate::gathering::{HostileFixture, SearchFixture};
    let dir = tempfile::tempdir().unwrap();
    let session = Session::with_hostile_fixture(HostileFixture::Search(SearchFixture::HuntTargets));
    let mut app = host_with_table(
        Table::new(session, dir.path().join("sideways-encounter.json")),
        false,
    );
    activate_choice(&mut app, "mythos:draw");
    activate_choice(&mut app, "search:decline-hunt");
    let view = app.world().resource::<Table>().view();
    let id = view.play.unwrap().pending_revelation.unwrap().card.id;
    assert_right_to_left_draw(&mut app, id);
}

#[test]
fn opening_deal_is_serial_from_actual_decks_and_pauses_without_restarting() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("opening.json");
    let mut app = host(path.clone());
    let camera = app.world().resource::<Orbit>().pose();
    activate_choice(&mut app, "lead:jacqueline");
    let committed = continuity::load_session(&path).unwrap();
    let first = committed.observe().investigators[2].hand[0].clone();
    assert!(
        app.world()
            .resource::<Table>()
            .view()
            .investigators
            .iter()
            .all(|player| player.hand.is_empty())
    );
    tick(&mut app, SHUFFLE_DURATION);
    let view = app.world().resource::<Table>().view();
    assert_eq!(
        view.investigators
            .iter()
            .map(|p| p.hand.len())
            .collect::<Vec<_>>(),
        [0, 0, 1]
    );
    assert!(view.choices.is_empty());
    let start = physical(&mut app, first.id);
    assert!((start.translation.x - layout::investigator_deck(2).x).abs() < 0.001);
    assert!(
        (start.rotation * Vec3::Y).y < -0.99,
        "The actual card back starts upward"
    );
    tick(&mut app, 0.25);
    let lifted = physical(&mut app, first.id);
    assert!(lifted.translation.y > start.translation.y);
    app.world_mut()
        .resource_mut::<Actions>()
        .0
        .push(Action::Inspect(first.title, first.code));
    app.update();
    let paused = physical(&mut app, first.id);
    for _ in 0..5 {
        tick(&mut app, 0.2);
    }
    assert_eq!(physical(&mut app, first.id), paused);
    app.world_mut()
        .resource_mut::<Actions>()
        .0
        .push(Action::Close);
    tick(&mut app, 0.05);
    assert_ne!(physical(&mut app, first.id), start);
    let mut previous = 1;
    let mut counts = vec![0, 0, 1];
    let mut arrived = vec![2];
    for _ in 0..160 {
        tick(&mut app, 0.1);
        let table = app.world().resource::<Table>();
        let view = table.view();
        let total: usize = view.investigators.iter().map(|p| p.hand.len()).sum();
        assert!(total == previous || total == previous + 1);
        if total > previous {
            let owner = view
                .investigators
                .iter()
                .enumerate()
                .position(|(index, player)| player.hand.len() > counts[index])
                .unwrap();
            arrived.push(owner);
        }
        counts = view
            .investigators
            .iter()
            .map(|player| player.hand.len())
            .collect();
        previous = total;
        if !table.is_presenting() {
            break;
        }
    }
    assert_eq!(arrived, [vec![2; 5], vec![0; 5], vec![1; 5]].concat());
    assert_eq!(app.world().resource::<Table>().view(), committed.observe());
    assert_eq!(app.world().resource::<Orbit>().pose(), camera);
    assert_eq!(continuity::load_session(path).unwrap(), committed);
}

#[test]
fn mulligan_moves_rejected_cards_out_deals_replacements_then_returns_them() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = host(dir.path().join("mulligan.json"));
    activate_choice(&mut app, "lead:tony");
    finish_presentation(&mut app);
    let before = app.world().resource::<Table>().view();
    let rejected = before.investigators[0].hand[..2].to_vec();
    for card in &rejected {
        activate_choice(&mut app, &format!("mulligan:{}", card.id));
    }
    let old_at = physical(&mut app, rejected[0].id);
    activate_choice(&mut app, "confirm-mulligan");
    assert_eq!(
        physical(&mut app, rejected[0].id).translation,
        old_at.translation
    );
    tick(&mut app, 0.25);
    let aside_entity = {
        let world = app.world_mut();
        world
            .query::<(Entity, &motion::PhysicalCard)>()
            .iter(world)
            .find(|(_, card)| card.0 == rejected[0].id)
            .unwrap()
            .0
    };
    click_mesh_observer(&mut app, aside_entity);
    app.update();
    assert_eq!(
        app.world()
            .resource::<Table>()
            .inspection
            .as_ref()
            .map(|(_, code)| code),
        Some(&rejected[0].code),
        "A set-aside card remains inspectable through its actual pointer observer"
    );
    let paused = physical(&mut app, rejected[0].id);
    tick(&mut app, 0.3);
    assert_eq!(physical(&mut app, rejected[0].id), paused);
    app.world_mut()
        .resource_mut::<Actions>()
        .0
        .push(Action::Close);
    app.update();
    let target = app.world().resource::<Table>().session.observe();
    let replacement_ids: Vec<_> = target.investigators[0]
        .hand
        .iter()
        .filter(|c| {
            !before.investigators[0]
                .hand
                .iter()
                .any(|old| old.id == c.id)
        })
        .map(|c| c.id)
        .collect();
    assert_eq!(replacement_ids.len(), 2);
    let mut saw_replacement = false;
    let mut saw_return = false;
    for _ in 0..80 {
        tick(&mut app, 0.1);
        let table = app.world().resource::<Table>();
        let view = table.view();
        if view.investigators[0]
            .hand
            .iter()
            .any(|c| replacement_ids.contains(&c.id))
        {
            saw_replacement = true;
            assert!(
                !view.investigators[0]
                    .hand
                    .iter()
                    .any(|c| rejected.iter().any(|old| old.id == c.id))
            );
        }
        let returning = table.presentation.returning(rejected[0].id).is_some();
        if returning {
            saw_return = true;
            assert!(
                replacement_ids
                    .iter()
                    .all(|id| view.investigators[0].hand.iter().any(|c| c.id == *id))
            );
        }
        if !table.is_presenting() {
            break;
        }
        if returning {
            let face = physical(&mut app, rejected[0].id).rotation;
            let back = back_rotation(&mut app, rejected[0].id);
            assert!((face * Vec3::NEG_Z).dot(Vec3::NEG_Z) > 0.98);
            assert!((back * Vec3::NEG_Z).dot(Vec3::NEG_Z) > 0.98);
        }
        let world = app.world_mut();
        let aside_captions = world
            .query::<&motion::CardLabel>()
            .iter(world)
            .filter_map(|label| world.get::<motion::PhysicalCard>(label.0))
            .filter(|physical| {
                rejected.iter().any(|card| card.id == physical.0)
                    && !view.investigators[0]
                        .hand
                        .iter()
                        .any(|card| card.id == physical.0)
            })
            .count();
        assert!(
            aside_captions <= usize::from(!returning),
            "The aside pile has one caption, and returning cards do not overlap the deck caption"
        );
    }
    assert!(saw_replacement && saw_return);
    assert_eq!(app.world().resource::<Table>().view(), target);
}

#[test]
fn an_asset_test_preview_never_shares_the_physical_cards_motion_identity() {
    let mut session = Session::with_hostile_fixture(
        crate::gathering::HostileFixture::SelectedWitness(crate::gathering::SelectedWitness::Mists),
    );
    let play = session.observe().play.unwrap();
    let asset = play.players[1]
        .assets
        .iter()
        .find(|asset| asset.card.code == "04029")
        .unwrap();
    let id = asset.card.id;
    let enemy = play
        .scenario
        .enemies
        .iter()
        .find(|enemy| enemy.card.code == "01160")
        .unwrap()
        .card
        .id;
    session
        .choose(
            session.observe().revision,
            &format!("action:ordinary:evade:{enemy}:spell:{id}"),
        )
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut app = host_with_table(Table::new(session, dir.path().join("preview.json")), false);
    finish_presentation(&mut app);
    let original = physical(&mut app, id);
    let positions = |app: &mut App| {
        let world = app.world_mut();
        let mut positions = world
            .query::<(&ContextTarget, &Transform)>()
            .iter(world)
            .filter(|(target, _)| target.source == controls::Source::Card(id))
            .map(|(_, at)| at.translation)
            .collect::<Vec<_>>();
        positions.sort_by(|a, b| a.x.total_cmp(&b.x));
        positions
    };
    let settled = positions(&mut app);
    assert_eq!(
        settled.len(),
        2,
        "The asset and its Test-area reference are both visible"
    );
    assert!(settled.contains(&layout::test_source()));
    app.world_mut().resource_mut::<Table>().dirty = true;
    tick(&mut app, 0.1);
    assert_eq!(physical(&mut app, id), original);
    assert_eq!(
        positions(&mut app),
        settled,
        "Rebuilding preserves both settled positions"
    );
}

#[test]
fn reduced_motion_and_reopen_keep_committed_setup_without_redrawing_rules() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("replay.json");
    let mut app = host(path.clone());
    activate_choice(&mut app, "lead:tony");
    app.world_mut()
        .resource_mut::<Actions>()
        .0
        .push(Action::Motion);
    app.update();
    assert!(!app.world().resource::<Table>().presentation.drawing());
    let saved = std::fs::read(&path).unwrap();
    let target = app.world().resource::<Table>().view();
    assert_eq!(
        target
            .investigators
            .iter()
            .map(|p| p.hand.len())
            .sum::<usize>(),
        15
    );
    assert_eq!(std::fs::read(&path).unwrap(), saved);
    let fresh = Table::open(path).unwrap();
    assert!(!fresh.presentation.drawing());
    assert_eq!(fresh.view(), target);
}

#[test]
fn equal_session_reopen_preserves_an_in_progress_deal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("equal-reopen.json");
    let mut app = host(path.clone());
    activate_choice(&mut app, "lead:tony");
    tick(&mut app, SHUFFLE_DURATION);
    tick(&mut app, 0.25);
    app.world_mut()
        .resource_mut::<Actions>()
        .0
        .push(Action::Utilities);
    app.update();
    let visible = app.world().resource::<Table>().view();
    let first = visible.investigators[0].hand[0].id;
    let position = physical(&mut app, first);
    let saved = std::fs::read(&path).unwrap();
    app.world_mut()
        .resource_mut::<Actions>()
        .0
        .push(Action::Reopen);
    tick(&mut app, 10.);
    assert_eq!(app.world().resource::<Table>().view(), visible);
    assert_eq!(physical(&mut app, first), position);
    assert!(app.world().resource::<Table>().is_presenting());
    assert_eq!(std::fs::read(&path).unwrap(), saved);
    app.world_mut()
        .resource_mut::<Actions>()
        .0
        .push(Action::Dismiss);
    tick(&mut app, 0.05);
    tick(&mut app, 0.05);
    assert_ne!(physical(&mut app, first), position);
    finish_presentation(&mut app);
    assert_eq!(
        app.world().resource::<Table>().view(),
        continuity::load_session(&path).unwrap().observe()
    );
    assert_eq!(std::fs::read(path).unwrap(), saved);
}

#[test]
fn changed_session_reopen_discards_the_old_deal_even_at_the_same_revision() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("changed-reopen.json");
    let mut app = host(path.clone());
    let mut alternate = app.world().resource::<Table>().session.clone();
    alternate.choose(0, "lead:patrice").unwrap();
    let alternate_path = dir.path().join("alternate.json");
    continuity::save_session(&alternate_path, &alternate).unwrap();
    activate_choice(&mut app, "lead:tony");
    tick(&mut app, 0.25);
    assert_eq!(
        app.world().resource::<Table>().view().revision,
        alternate.observe().revision
    );
    assert!(app.world().resource::<Table>().is_presenting());
    // A separately saved legal branch supplies a different Session at the same revision.
    std::fs::copy(&alternate_path, &path).unwrap();
    let saved = std::fs::read(&path).unwrap();
    app.world_mut()
        .resource_mut::<Actions>()
        .0
        .push(Action::Reopen);
    tick(&mut app, 0.);
    assert_eq!(app.world().resource::<Table>().view(), alternate.observe());
    assert!(!app.world().resource::<Table>().is_presenting());
    assert_eq!(std::fs::read(&path).unwrap(), saved);
    tick(&mut app, 10.);
    assert_eq!(app.world().resource::<Table>().view(), alternate.observe());
}

#[test]
fn encounter_card_leaves_its_deck_reveals_in_test_and_moves_to_its_actual_discard() {
    use crate::gathering::{HostileFixture, SearchFixture};
    let dir = tempfile::tempdir().unwrap();
    let session = Session::with_hostile_fixture(HostileFixture::Search(SearchFixture::HuntTargets));
    let mut app = host_with_table(
        Table::new(session, dir.path().join("encounter.json")),
        false,
    );
    activate_choice(&mut app, "mythos:draw");
    activate_choice(&mut app, "search:decline-hunt");
    let view = app.world().resource::<Table>().view();
    let card = view.play.unwrap().pending_revelation.unwrap().card;
    assert_eq!(
        card.code, "01118",
        "Flesh-Eater has no Attic to spawn at in this fixture"
    );
    let from = physical(&mut app, card.id);
    assert!((from.translation.x - layout::ENCOUNTER_DECK.x).abs() < 0.001);
    assert!((from.rotation * Vec3::Y).y < -0.99);
    let mut saw_reveal = false;
    let mut saw_departure = false;
    let mut read = false;
    for _ in 0..80 {
        tick(&mut app, 0.1);
        let at = physical(&mut app, card.id);
        if at.translation.z > 30. && at.translation.y < 0.06 {
            saw_reveal = true;
            assert!((at.rotation * Vec3::Y).y > 0.99);
        }
        if !read && rendered_text(&mut app).contains("ENCOUNTER CARD") {
            assert!(saw_reveal, "Reading follows the face-up arrival");
            super::encounter::continue_reading(&mut app);
            read = true;
        }
        if app
            .world()
            .resource::<Table>()
            .view()
            .play
            .unwrap()
            .encounter_discard
            .iter()
            .any(|c| c.id == card.id)
            && !at.translation.abs_diff_eq(layout::ENCOUNTER_DISCARD, 0.001)
        {
            saw_departure = true;
        }
        if !app.world().resource::<Table>().is_presenting() {
            break;
        }
    }
    assert!(saw_reveal && read && saw_departure);
    assert!(
        physical(&mut app, card.id)
            .translation
            .abs_diff_eq(layout::ENCOUNTER_DISCARD, 0.001)
    );
}
