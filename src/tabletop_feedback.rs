//! Presentation feedback shared by the two tables. Adapters own action legality,
//! modal capture and pending choices; this module never dispatches a game action.
//!
//! The hover and availability marks are `unfolded_tabletop::card_marks`, lifted
//! from this module so that Between Tides marks its cards with them. This module
//! keeps Arkham's look and pacing of them: the outlines and the rim, their
//! colours, the fade and the breath, presentation time and the redraws they ask
//! for. The menu source, the pending choice and the commitment badge stay here.

use crate::tabletop_pacing::{Presentation, Redraw};
mod commitment;
pub(crate) mod menu;
use bevy::{
    camera::visibility::VisibilitySystems,
    input_focus::{InputFocus, tab_navigation::TabNavigationPlugin},
    prelude::*,
    ui::Pressed,
};
pub(crate) use commitment::Contribution;
/// `blocked`: inspection, other modals and native dialogs capture the table
/// pointer. `reduced_motion` steadies every mark.
pub(crate) use unfolded_tabletop::card_marks::MarkSettings as FeedbackSettings;
use unfolded_tabletop::card_marks::{
    CardMarkSystems, CardMarks, CardMarksPlugin, Mark, MarkKind, MarkMotion, MarksMoving,
};

const NEUTRAL: Color = Color::srgb(0.12, 0.19, 0.21);
const HOVER: Color = Color::srgb(0.24, 0.40, 0.39);
const GOLD: Color = Color::srgb(0.86, 0.69, 0.37);
const TEAL: Color = Color::srgb(0.25, 0.88, 0.76);
/// The hover frame fades in over 0.12 s; available choices breathe 0.46 ± 0.18
/// over 3.2 s.
const MOTION: MarkMotion = MarkMotion {
    fade_in: 0.12,
    legal_rest: 0.46,
    legal_swing: 0.18,
    legal_period: 3.2,
};
pub(crate) const KEYBOARD_HINT: &str = "Tab / Shift+Tab: move\nEnter / Space: choose · Esc: close";

/// Contextual choices and reveal controls share this style; utility controls retain theirs.
#[derive(Component)]
pub(crate) struct ContextButton;

/// A disclosure retains keyboard/hover feedback without looking like a game action.
#[derive(Component)]
pub(crate) struct DisclosureButton;

/// Presentation-only opacity; hover and keyboard focus retain their shared style.
#[derive(Component)]
pub(crate) struct FeedbackOpacity(pub f32);

pub(crate) fn context_button() -> impl Bundle {
    (ContextButton, Outline::new(px(2), px(2), Color::NONE))
}

/// Add only to currently clickable faces. Inspection counts as interaction.
#[derive(Component, Default)]
#[require(CardMarks)]
pub(crate) struct CardFeedback {
    /// Current contextual gameplay choices, supplied by the rules adapter.
    pub opportunity: bool,
    pub menu_source: bool,
    pub pending_choice: bool,
    pub commitment: Option<Contribution>,
    pub symbol_font: Handle<Font>,
}

/// Arkham's own marks, beside the shared hover and availability marks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cue {
    MenuSource,
    PendingChoice,
}

#[derive(Component)]
struct CardCue {
    card: Entity,
    kind: Cue,
}

pub(crate) struct FeedbackPlugin;

impl Plugin for FeedbackPlugin {
    fn build(&self, app: &mut App) {
        // DefaultPlugins supplies focus and input dispatch, but tab navigation
        // must be installed explicitly on the production path used by both tables.
        if !app.is_plugin_added::<TabNavigationPlugin>() {
            app.add_plugins(TabNavigationPlugin);
        }
        app.add_plugins(CardMarksPlugin::<Presentation>::default())
            .insert_resource(MOTION)
            .add_systems(
                PostUpdate,
                (
                    (button_feedback, cues).before(VisibilitySystems::VisibilityPropagate),
                    offer_choices.before(CardMarkSystems),
                    pace_marks.after(CardMarkSystems),
                ),
            );
        app.add_systems(
            PostUpdate,
            commitment::badges.before(bevy::ui::UiSystems::Layout),
        );
    }
}

/// Child geometry follows the face's full transform, including the upright books.
/// Handles are owned by those children and released when their card despawns.
pub(crate) fn attach_card_feedback(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    card: Entity,
    width: f32,
    length: f32,
    surface_height: f32,
) {
    commands.entity(card).insert(CardFeedback::default());
    commitment::attach(
        commands,
        card,
        Vec3::new(0.0, surface_height + 0.04, -length * 0.5),
    );
    let cube = meshes.add(Cuboid::from_size(Vec3::ONE));
    for (kind, color, name) in [
        (
            Ok(MarkKind::Pointed),
            Color::srgb(0.76, 0.91, 0.91),
            "Card hover frame",
        ),
        (
            Err(Cue::MenuSource),
            Color::srgb(0.40, 0.72, 0.85),
            "Card menu source",
        ),
        (Err(Cue::PendingChoice), GOLD, "Card pending choice"),
        (Ok(MarkKind::Legal), TEAL, "Available gameplay choices"),
    ] {
        let material = materials.add(StandardMaterial {
            base_color: color,
            unlit: true,
            alpha_mode: AlphaMode::Blend,
            ..default()
        });
        let mut marker = commands.spawn((
            Name::new(name),
            Transform::from_translation(Vec3::Y * surface_height),
            Visibility::Hidden,
            Pickable::IGNORE,
            MeshMaterial3d(material.clone()),
        ));
        match kind {
            Ok(kind) => marker.insert(Mark::new(card, kind)),
            Err(kind) => marker.insert(CardCue { card, kind }),
        };
        let marker = marker.id();
        commands.entity(card).add_child(marker);
        match kind {
            Ok(kind) => {
                // Continuous rounded outlines.
                let padding = if kind == MarkKind::Legal { 0.10 } else { 0.0 };
                let segment = commands
                    .spawn((
                        Mesh3d(meshes.add(crate::tabletop_pieces::card_shape::outline(
                            width + padding,
                            length + padding,
                        ))),
                        MeshMaterial3d(material.clone()),
                        Transform::from_translation(Vec3::Y * 0.018),
                        Pickable::IGNORE,
                    ))
                    .id();
                commands.entity(marker).add_child(segment);
            }
            Err(kind) => {
                for (position, scale) in segments(kind, width, length) {
                    let segment = commands
                        .spawn((
                            Mesh3d(cube.clone()),
                            MeshMaterial3d(material.clone()),
                            Transform::from_translation(position).with_scale(scale),
                            Pickable::IGNORE,
                        ))
                        .id();
                    commands.entity(marker).add_child(segment);
                }
            }
        }
    }
}

/// A model's rim follows its local transform, including scale and presentation motion.
pub(crate) fn attach_model_feedback(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    model: Entity,
    radius: f32,
    height: f32,
) {
    commands
        .entity(model)
        .insert(CardFeedback::default())
        .with_children(|parent| {
            parent.spawn((
                Name::new("Available gameplay choices"),
                Mark::new(model, MarkKind::Legal),
                Mesh3d(meshes.add(Annulus::new(radius + 0.025, radius + 0.07))),
                MeshMaterial3d(materials.add(StandardMaterial {
                    base_color: TEAL,
                    alpha_mode: AlphaMode::Blend,
                    unlit: true,
                    ..default()
                })),
                Transform::from_xyz(0., height, 0.)
                    .with_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2)),
                Visibility::Hidden,
                Pickable::IGNORE,
            ));
        });
}

fn segments(kind: Cue, width: f32, length: f32) -> Vec<(Vec3, Vec3)> {
    // All marks lie just outside and above the card face. They never cover text.
    let x = width * 0.5 + 0.045;
    let z = length * 0.5 + 0.045;
    let y = 0.018;
    match kind {
        Cue::MenuSource => vec![(
            Vec3::new(0.0, y, z + 0.09),
            Vec3::new(width * 0.42, 0.035, 0.055),
        )],
        Cue::PendingChoice => {
            let corner = width.min(length) * 0.22;
            let mut bars = Vec::with_capacity(8);
            for side_x in [-1.0, 1.0] {
                for side_z in [-1.0, 1.0] {
                    let x = x + 0.065;
                    let z = z + 0.065;
                    bars.push((
                        Vec3::new(side_x * (x - corner * 0.5), y, side_z * z),
                        Vec3::new(corner, 0.035, 0.045),
                    ));
                    bars.push((
                        Vec3::new(side_x * x, y, side_z * (z - corner * 0.5)),
                        Vec3::new(0.045, 0.035, corner),
                    ));
                }
            }
            bars
        }
    }
}

#[allow(clippy::type_complexity)]
fn button_feedback(
    mut buttons: Query<
        (
            Entity,
            &bevy::picking::hover::Hovered,
            Has<Pressed>,
            &mut BackgroundColor,
            &mut Outline,
            Option<&FeedbackOpacity>,
            Has<DisclosureButton>,
        ),
        With<ContextButton>,
    >,
    focus: Option<Res<InputFocus>>,
) {
    for (entity, hover, pressed, mut background, mut outline, opacity, disclosure) in &mut buttons {
        background.0 = if pressed {
            GOLD
        } else if hover.0 {
            HOVER
        } else if disclosure {
            Color::NONE
        } else {
            NEUTRAL
        };
        // Focus remains visible on the initial keyboard target, independently of hover.
        outline.color = if focus
            .as_ref()
            .is_some_and(|focus| focus.get() == Some(entity))
        {
            GOLD
        } else {
            Color::NONE
        };
        if let Some(opacity) = opacity {
            background.0 = background.0.with_alpha(background.0.alpha() * opacity.0);
            outline.color = outline.color.with_alpha(outline.color.alpha() * opacity.0);
        }
    }
}

/// The rules adapter's current choices are the cards the shared mark calls legal.
fn offer_choices(mut cards: Query<(&CardFeedback, &mut CardMarks), Changed<CardFeedback>>) {
    for (feedback, mut marks) in &mut cards {
        marks.set_if_neq(CardMarks {
            legal: feedback.opportunity,
        });
    }
}

/// The menu source and the pending choice show whole while their card asks for them.
fn cues(cards: Query<&CardFeedback>, mut cues: Query<(&CardCue, &mut Visibility)>) {
    for (cue, mut visibility) in &mut cues {
        let wanted = cards.get(cue.card).is_ok_and(|card| match cue.kind {
            Cue::MenuSource => card.menu_source,
            Cue::PendingChoice => card.pending_choice,
        });
        visibility.set_if_neq(if wanted {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
}

/// A hover still fading in holds the display rate; a breathing choice only
/// decorates, since its phase comes from presentation time.
fn pace_marks(moving: Res<MarksMoving>, redraw: Option<ResMut<Redraw>>) {
    let Some(mut redraw) = redraw else {
        return;
    };
    if moving.fading {
        redraw.request();
    } else if moving.breathing {
        redraw.decorate();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tabletop_pacing::PresentationTime;
    use bevy::picking::{
        backend::HitData,
        hover::{HoverMap, Hovered},
        pointer::PointerId,
    };
    use std::time::Duration;

    fn test_app() -> (App, Entity) {
        let mut app = App::new();
        app.init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<HoverMap>()
            .init_resource::<InputFocus>()
            .init_resource::<PresentationTime>()
            .add_plugins(bevy::transform::TransformPlugin)
            .add_plugins(FeedbackPlugin);
        let mut window = Window {
            focused: true,
            ..default()
        };
        window.set_cursor_position(Some(Vec2::new(30.0, 30.0)));
        let window = app.world_mut().spawn(window).id();
        (app, window)
    }

    fn add_card(app: &mut App) -> Entity {
        let card = app
            .world_mut()
            .spawn(Transform::from_rotation(Quat::from_rotation_x(1.2)))
            .id();
        app.world_mut()
            .resource_scope(|world, mut meshes: Mut<Assets<Mesh>>| {
                world.resource_scope(|world, mut materials: Mut<Assets<StandardMaterial>>| {
                    let mut commands = world.commands();
                    attach_card_feedback(
                        &mut commands,
                        &mut meshes,
                        &mut materials,
                        card,
                        2.0,
                        2.8,
                        0.0,
                    );
                });
            });
        app.world_mut().flush();
        card
    }

    fn point_at(app: &mut App, entity: Entity) {
        app.world_mut()
            .resource_mut::<HoverMap>()
            .entry(PointerId::Mouse)
            .or_default()
            .insert(entity, HitData::new(Entity::PLACEHOLDER, 1.0, None, None));
    }

    /// The shared mark's opacity as last drawn.
    fn opacity(app: &mut App, kind: MarkKind) -> f32 {
        app.world_mut()
            .query::<&Mark>()
            .iter(app.world())
            .find(|mark| mark.kind() == kind)
            .unwrap()
            .opacity()
    }

    /// Whether one of Arkham's own marks shows.
    fn cued(app: &mut App, kind: Cue) -> bool {
        app.world_mut()
            .query::<(&CardCue, &Visibility)>()
            .iter(app.world())
            .find(|(cue, _)| cue.kind == kind)
            .map(|(_, visibility)| *visibility != Visibility::Hidden)
            .unwrap()
    }

    #[test]
    fn keyboard_focus_never_consumes_the_pointer_hover_feedback() {
        let (mut app, _) = test_app();
        let focused = app
            .world_mut()
            .spawn((context_button(), Hovered(false), BackgroundColor(GOLD)))
            .id();
        app.world_mut()
            .resource_mut::<InputFocus>()
            .set(focused, bevy::input_focus::FocusCause::Auto);
        app.update();
        assert_eq!(
            app.world().get::<BackgroundColor>(focused).unwrap().0,
            NEUTRAL
        );
        assert_eq!(app.world().get::<Outline>(focused).unwrap().color, GOLD);
        app.world_mut().entity_mut(focused).insert(Hovered(true));
        app.update();
        assert_eq!(
            app.world().get::<BackgroundColor>(focused).unwrap().0,
            HOVER
        );
        assert_eq!(app.world().get::<Outline>(focused).unwrap().color, GOLD);
    }

    #[test]
    fn availability_breathes_without_hiding_and_selection_keeps_distinct_marks() {
        let (mut app, window) = test_app();
        let card = add_card(&mut app);
        app.world_mut()
            .get_mut::<Window>(window)
            .unwrap()
            .set_cursor_position(None);
        app.world_mut()
            .get_mut::<CardFeedback>(card)
            .unwrap()
            .commitment = Some(Contribution {
            bonus: 4,
            skill: crate::tabletop_support::symbols::Skill::Willpower,
        });
        app.world_mut()
            .get_mut::<CardFeedback>(card)
            .unwrap()
            .opportunity = true;
        app.update();
        assert!((opacity(&mut app, MarkKind::Legal) - 0.46).abs() < 0.001);
        app.world_mut()
            .resource_mut::<PresentationTime>()
            .advance_by(Duration::from_millis(800));
        app.update();
        assert!((opacity(&mut app, MarkKind::Legal) - 0.64).abs() < 0.001);
        assert_eq!(opacity(&mut app, MarkKind::Pointed), 0.0);
        assert!(!cued(&mut app, Cue::PendingChoice));
        assert!(
            app.world_mut()
                .query::<&AccessibleLabel>()
                .iter(app.world())
                .any(|label| label.0 == "+4 willpower")
        );
        app.world_mut()
            .get_mut::<CardFeedback>(card)
            .unwrap()
            .pending_choice = true;
        app.update();
        assert!(opacity(&mut app, MarkKind::Legal) > 0.0);
        assert!(cued(&mut app, Cue::PendingChoice));
        assert!(
            app.world_mut()
                .query::<&AccessibleLabel>()
                .iter(app.world())
                .any(|label| label.0 == "Selected · +4 willpower")
        );
        app.world_mut()
            .get_mut::<CardFeedback>(card)
            .unwrap()
            .commitment = None;
        app.world_mut()
            .get_mut::<CardFeedback>(card)
            .unwrap()
            .opportunity = false;
        app.update();
        assert_eq!(opacity(&mut app, MarkKind::Legal), 0.0);
        assert!(cued(&mut app, Cue::PendingChoice));
        app.world_mut().despawn(card);
        assert_eq!(
            app.world_mut()
                .query::<&commitment::Badge>()
                .iter(app.world())
                .count(),
            0
        );
    }

    #[test]
    fn hover_settles_and_clears_without_erasing_pending_choice_or_menu_source() {
        let (mut app, window) = test_app();
        let card = add_card(&mut app);
        *app.world_mut().get_mut::<CardFeedback>(card).unwrap() = CardFeedback {
            menu_source: true,
            pending_choice: true,
            ..default()
        };
        point_at(&mut app, card);
        app.world_mut()
            .resource_mut::<PresentationTime>()
            .advance_by(Duration::from_millis(60));
        app.update();
        assert!((opacity(&mut app, MarkKind::Pointed) - 0.5).abs() < 0.001);
        app.update();
        assert_eq!(opacity(&mut app, MarkKind::Pointed), 1.0);
        app.world_mut()
            .get_mut::<Window>(window)
            .unwrap()
            .set_cursor_position(None);
        app.update();
        assert_eq!(opacity(&mut app, MarkKind::Pointed), 0.0);
        assert!(cued(&mut app, Cue::MenuSource));
        assert!(cued(&mut app, Cue::PendingChoice));
        let world = app.world_mut();
        let (_, children) = world
            .query::<(&Mark, &Children)>()
            .iter(world)
            .find(|(mark, _)| mark.kind() == MarkKind::Pointed)
            .unwrap();
        assert_eq!(children.len(), 1);
        assert!(world.get::<Mesh3d>(children[0]).is_some());
        assert_eq!(segments(Cue::MenuSource, 2.0, 2.8).len(), 1);
        assert_eq!(segments(Cue::PendingChoice, 2.0, 2.8).len(), 8);
    }

    #[test]
    fn reduced_motion_is_static_and_ui_modal_focus_loss_block_hover() {
        let (mut app, window) = test_app();
        let card = add_card(&mut app);
        app.world_mut()
            .resource_mut::<FeedbackSettings>()
            .reduced_motion = true;
        app.world_mut()
            .get_mut::<CardFeedback>(card)
            .unwrap()
            .opportunity = true;
        point_at(&mut app, card);
        app.update();
        assert_eq!(opacity(&mut app, MarkKind::Pointed), 1.0);
        assert_eq!(opacity(&mut app, MarkKind::Legal), 0.46);
        app.world_mut()
            .resource_mut::<PresentationTime>()
            .advance_by(Duration::from_secs(1));
        app.update();
        assert_eq!(opacity(&mut app, MarkKind::Legal), 0.46);
        let ui = app.world_mut().spawn(Node::default()).id();
        point_at(&mut app, ui);
        app.update();
        assert_eq!(opacity(&mut app, MarkKind::Pointed), 0.0);
        app.world_mut()
            .resource_mut::<HoverMap>()
            .get_mut(&PointerId::Mouse)
            .unwrap()
            .remove(&ui);
        app.world_mut().resource_mut::<FeedbackSettings>().blocked = true;
        app.update();
        assert_eq!(opacity(&mut app, MarkKind::Pointed), 0.0);
        app.world_mut().resource_mut::<FeedbackSettings>().blocked = false;
        app.world_mut().get_mut::<Window>(window).unwrap().focused = false;
        app.update();
        assert_eq!(opacity(&mut app, MarkKind::Pointed), 0.0);
        app.world_mut().get_mut::<Window>(window).unwrap().focused = true;
        app.update();
        assert_eq!(opacity(&mut app, MarkKind::Pointed), 1.0);
    }

    #[test]
    fn tilted_face_marks_follow_the_card_without_replacing_geometry_on_hover() {
        let (mut app, _) = test_app();
        let card = add_card(&mut app);
        app.update();
        let marker_entities = app.world().get::<Children>(card).unwrap().to_vec();
        assert_eq!(marker_entities.len(), 4);
        let pose = Transform::from_xyz(3.0, 1.0, -2.0).with_rotation(Quat::from_rotation_x(1.4));
        app.world_mut().entity_mut(card).insert(pose);
        point_at(&mut app, card);
        app.world_mut()
            .resource_mut::<FeedbackSettings>()
            .reduced_motion = true;
        app.update();
        assert_eq!(
            app.world().get::<Children>(card).unwrap().to_vec(),
            marker_entities
        );
        let normal = pose.rotation * Vec3::Y;
        for marker in marker_entities {
            for segment in app.world().get::<Children>(marker).unwrap() {
                let actual = app
                    .world()
                    .get::<GlobalTransform>(*segment)
                    .unwrap()
                    .translation();
                let local = app.world().get::<Transform>(*segment).unwrap().translation;
                assert!(actual.abs_diff_eq(pose.transform_point(local), 0.0001));
                assert!((actual - pose.translation).dot(normal) > 0.0);
                assert_eq!(
                    app.world().get::<Pickable>(*segment),
                    Some(&Pickable::IGNORE)
                );
            }
        }
        app.world_mut().despawn(card);
        let world = app.world_mut();
        assert_eq!(world.query::<&Mark>().iter(world).count(), 0);
        assert_eq!(world.query::<&CardCue>().iter(world).count(), 0);
    }
}
