//! The physical presentation established by the Party tabletop. Rules adapters
//! supply public facts and attach their own selection and scene-lifetime data.

use crate::{
    tabletop_counters as counters, tabletop_feedback as feedback, tabletop_layout as layout,
};
use bevy::prelude::*;
use unfolded_tabletop::{card::TurningCard, card_pile::CardPile};

pub(crate) mod card_shape;

pub(crate) const CARD_WIDTH: f32 = 1.35;
pub(crate) const CARD_LENGTH: f32 = 1.89;
pub(crate) const TURNING_CARD: TurningCard = TurningCard::new(
    CARD_WIDTH,
    CARD_LENGTH,
    card_shape::CORNER_FRACTION,
    0.005,
    0.001,
);
/// One card's share of a deck's height; the deck's side shows a seam between each two.
pub(crate) const CARD_THICKNESS: f32 = 0.0065;
const DECK_BACK_GAP: f32 = 0.002;
/// A deck: a pile of cards with a card back lying on its top, drawn by the
/// shared pile.
const DECK: CardPile = CardPile::new(CARD_WIDTH, CARD_LENGTH, CARD_THICKNESS, DECK_BACK_GAP);
const PAPER: Color = Color::srgb(0.91, 0.89, 0.81);

#[derive(Component)]
pub(crate) struct WorldLabel(pub Vec3, pub bool);

/// Card titles wrap inside their projected lane instead of overlapping neighbors.
#[derive(Component)]
pub(crate) struct CardCaption;

impl CardCaption {
    pub(crate) fn width(camera: &Camera, transform: &GlobalTransform, at: Vec3) -> Option<f32> {
        // The closest card centers (the hand) are 1.93 world units apart.
        // Leave a gap on both sides, while retaining Party's 190px maximum.
        let left = camera
            .world_to_viewport(transform, at - Vec3::X * 0.875)
            .ok()?;
        let right = camera
            .world_to_viewport(transform, at + Vec3::X * 0.875)
            .ok()?;
        // At a sideways orbit the lane runs vertically on screen; its length
        // still provides readable wrapping space for upright UI text.
        Some(left.distance(right).clamp(1., 190.))
    }
}

pub(crate) fn label(
    commands: &mut Commands,
    value: impl Into<String>,
    at: Vec3,
    heading: bool,
    symbol_font: &Handle<Font>,
) -> Entity {
    commands
        .spawn((
            crate::tabletop_harm_text::ui(
                value,
                if heading { 18. } else { 13. },
                PAPER,
                symbol_font,
            ),
            TextLayout::justify(Justify::Center),
            Node {
                position_type: PositionType::Absolute,
                width: px(190.),
                ..default()
            },
            Pickable::IGNORE,
            WorldLabel(at, heading),
        ))
        .id()
}

pub(crate) fn card(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    image: Option<Handle<Image>>,
    transform: Transform,
    title: impl Into<String>,
) -> Entity {
    let entity = commands
        .spawn((
            Name::new(title.into()),
            Mesh3d(meshes.add(TURNING_CARD.face_mesh())),
            MeshMaterial3d(materials.add(StandardMaterial {
                base_color_texture: image,
                unlit: true,
                ..default()
            })),
            transform,
        ))
        .id();
    feedback::attach_card_feedback(
        commands,
        meshes,
        materials,
        entity,
        CARD_WIDTH,
        CARD_LENGTH,
        0.,
    );
    entity
}

pub(crate) struct Deck {
    pub body: Entity,
    pub top: Entity,
    pub body_offset_y: f32,
    pub top_offset_y: f32,
}

pub(crate) struct ChaosArea {
    pub bag: Entity,
    pub entities: Vec<Entity>,
}

pub(crate) fn chaos_area(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    bag_count: usize,
    curse_pool: Option<u8>,
    symbol_font: &Handle<Font>,
    pouch: &Handle<WorldAsset>,
) -> ChaosArea {
    let bag_at = layout::test_bag();
    let bag = commands
        .spawn((
            Name::new("Chaos bag"),
            Transform::from_translation(bag_at),
            Visibility::default(),
        ))
        .with_children(|parent| {
            // The authored origin is under the pouch body; cord tips must not
            // influence centering. Keep the selectable/cue root unscaled.
            parent.spawn((
                WorldAssetRoot(pouch.clone()),
                Transform::from_xyz(0.0, layout::MAT_TOP - bag_at.y, 0.0)
                    .with_scale(Vec3::splat(5.0)),
            ));
        })
        .id();
    let bag_label = label(
        commands,
        format!("Chaos bag\n{bag_count} tokens"),
        bag_at + Vec3::Z * 0.9,
        false,
        symbol_font,
    );
    let pool_at = layout::test_curse_pool();
    let pool = commands
        .spawn((
            Name::new("Curse pool"),
            Mesh3d(meshes.add(Cylinder::new(0.6, 0.12))),
            MeshMaterial3d(materials.add(Color::srgb(0.25, 0.16, 0.32))),
            Transform::from_translation(pool_at),
            Pickable::IGNORE,
        ))
        .id();
    let pool_label = label(
        commands,
        curse_pool.map_or_else(
            || "Curse pool\nCount not recorded".into(),
            |count| format!("Curse pool\n{count} tokens"),
        ),
        pool_at + Vec3::Z * 0.9,
        false,
        symbol_font,
    );
    ChaosArea {
        bag,
        entities: vec![bag, bag_label, pool, pool_label],
    }
}

pub(crate) fn deck(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    image: Option<Handle<Image>>,
    count: usize,
    at: Vec3,
) -> Deck {
    // An empty deck still shows one card's thickness.
    let cards = count.max(1);
    let base = Transform::from_translation(at);
    let body_pose = DECK.body_pose(Transform::IDENTITY, cards);
    let top_pose = DECK.top_pose(Transform::IDENTITY, cards);
    let body = commands
        .spawn((
            Mesh3d(meshes.add(DECK.body(cards))),
            MeshMaterial3d(materials.add(PAPER)),
            base * body_pose,
            Pickable::IGNORE,
        ))
        .id();
    // The top shows a card back; no deck here lies with its top card face up.
    let top = commands
        .spawn((
            Mesh3d(meshes.add(DECK.top())),
            MeshMaterial3d(materials.add(StandardMaterial {
                base_color_texture: image,
                unlit: true,
                ..default()
            })),
            base * top_pose,
        ))
        .id();
    Deck {
        body,
        top,
        body_offset_y: body_pose.translation.y,
        top_offset_y: top_pose.translation.y,
    }
}

pub(crate) struct ActionState {
    pub allowance: u8,
    pub spent: u8,
    pub turn_ended: bool,
    pub additional: Option<bool>,
    pub additional_eligible: bool,
}

pub(crate) struct InvestigatorCounters {
    pub index: usize,
    pub resources: u8,
    pub clues: u8,
    pub damage: u8,
    pub health: u8,
    pub horror: u8,
    pub sanity: u8,
    pub actions: Option<ActionState>,
}

pub(crate) fn investigator_counters(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    panel: InvestigatorCounters,
    image: impl Fn(&str) -> Option<Handle<Image>>,
) -> Vec<Entity> {
    let mut entities = Vec::new();
    for (kind, amount, role, at) in [
        (
            counters::CounterKind::Resource,
            panel.resources,
            "token/resource",
            layout::investigator_resource(panel.index),
        ),
        (
            counters::CounterKind::Clue,
            panel.clues,
            "token/clue",
            layout::investigator_clue(panel.index),
        ),
    ] {
        if let Some((token, caption)) = counters::spawn_count(
            commands,
            meshes,
            materials,
            counters::CounterVisual {
                kind,
                amount,
                image: image(role),
                at,
                scale: 0.85,
            },
        ) {
            entities.extend([token, caption]);
        }
    }
    if let Some(actions) = panel.actions {
        let class = layout::investigator_class(panel.index);
        let name = class.asset_name();
        entities.extend(counters::spawn_actions_with_allowance(
            commands,
            meshes,
            materials,
            counters::ActionRow {
                investigator: panel.index,
                turn_ended: actions.turn_ended,
                additional: actions.additional,
                additional_eligible: actions.additional_eligible,
                class,
                icon: image(&format!("class/{name}/icon")),
                background: image(&format!("class/{name}/background")),
            },
            actions.allowance,
            actions.spent,
        ));
    }
    for (amount, capacity, horror, role, title) in [
        (panel.damage, panel.health, false, "token/damage", "Damage"),
        (panel.horror, panel.sanity, true, "token/horror", "Horror"),
    ] {
        let at = layout::investigator_harm(panel.index, horror);
        let art = image(role);
        let caption = layout::investigator_harm_caption(panel.index, horror);
        let value = format!("{amount}/{capacity}");
        entities.push(crate::tabletop_harm_tokens::spawn(
            commands, meshes, materials, art, at, horror,
        ));
        entities.push(
            commands
                .spawn((
                    Text::new(value),
                    AccessibleLabel::new(format!("{title} {amount}/{capacity}")),
                    TextFont {
                        font_size: FontSize::Px(11.),
                        ..default()
                    },
                    TextColor(PAPER),
                    TextLayout::justify(Justify::Center),
                    Node {
                        position_type: PositionType::Absolute,
                        width: px(80.),
                        ..default()
                    },
                    WorldLabel(caption, false),
                    Pickable::IGNORE,
                ))
                .id(),
        );
    }
    entities
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{camera::primitives::MeshAabb, ecs::world::CommandQueue};

    #[test]
    fn party_decks_keep_card_sized_tops_and_count_driven_thickness() {
        let mut world = World::new();
        let mut meshes = Assets::<Mesh>::default();
        let mut materials = Assets::<StandardMaterial>::default();
        for count in [0, 1, 34, 45] {
            let mut queue = CommandQueue::default();
            let pieces = deck(
                &mut Commands::new(&mut queue, &world),
                &mut meshes,
                &mut materials,
                None,
                count,
                Vec3::ZERO,
            );
            queue.apply(&mut world);
            let body = meshes
                .get(&world.get::<Mesh3d>(pieces.body).unwrap().0)
                .unwrap()
                .get_aabb()
                .unwrap();
            let height = count.max(1) as f32 * 0.0065;
            assert!((body.half_extents.y * 2. - height).abs() < 0.0001);
            assert!((body.half_extents.x * 2. - 1.35).abs() < 0.0001);
            assert!((body.half_extents.z * 2. - 1.89).abs() < 0.0001);
            // The side shows each card's edge: a deck of two or more has
            // seams whose faces turn up toward the light; one card has none.
            let Some(bevy::mesh::VertexAttributeValues::Float32x3(normals)) = meshes
                .get(&world.get::<Mesh3d>(pieces.body).unwrap().0)
                .unwrap()
                .attribute(Mesh::ATTRIBUTE_NORMAL)
            else {
                panic!("deck normals")
            };
            let seams = normals
                .iter()
                .any(|normal| normal[1] > 0.1 && normal[1] < 0.99);
            assert_eq!(seams, count >= 2, "{count} cards");
            assert_eq!(
                world.get::<Transform>(pieces.top).unwrap().translation.y,
                height + 0.002
            );
            assert!(world.get::<Pickable>(pieces.top).is_none());
        }
    }
}
