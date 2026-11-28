//! Anonymous, face-down deck choreography driven by the presentation clock.
use super::*;
use crate::{
    gathering::DrawSource,
    tabletop_pieces::{self, CARD_LENGTH, CARD_THICKNESS, CARD_WIDTH, DECK_BACK_GAP},
};
use unfolded_tabletop::{
    card_motion::{CardMove, Lift},
    card_shuffle::{self, Shuffle},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Operation {
    Shuffle {
        source: DrawSource,
        count: usize,
    },
    Recycle {
        source: DrawSource,
        count: usize,
        base: usize,
    },
    Take {
        source: DrawSource,
        remaining: usize,
        held: usize,
    },
}

impl Operation {
    pub(super) fn source(self) -> DrawSource {
        match self {
            Self::Shuffle { source, .. }
            | Self::Recycle { source, .. }
            | Self::Take { source, .. } => source,
        }
    }
    pub(super) fn duration(self) -> f32 {
        match self {
            Self::Shuffle { count, .. } => card_shuffle::duration(count),
            _ => draws::DURATION,
        }
    }

    fn packets(self) -> Vec<(usize, Motion)> {
        let deck = draws::deck_position(self.source());
        match self {
            Self::Shuffle { count, .. } => Shuffle::new(
                deck,
                count,
                Vec2::new(CARD_WIDTH, CARD_LENGTH),
                CARD_THICKNESS,
            )
            .packets()
            .map(|packet| (packet.cards(), Motion::Shuffle(packet)))
            .collect(),
            Self::Recycle { count: 0, .. } => vec![],
            Self::Recycle {
                source,
                count,
                base,
            } => {
                let discard = match source {
                    DrawSource::Investigator(who) => layout::investigator_discard(who.index()),
                    DrawSource::Encounter => layout::ENCOUNTER_DISCARD,
                };
                let destination = deck + Vec3::Y * (base as f32 * CARD_THICKNESS);
                vec![(count, Motion::carry(discard, destination, 0.55))]
            }
            Self::Take {
                remaining, held, ..
            } => {
                let start = deck + Vec3::Y * ((remaining + 1) as f32 * CARD_THICKNESS);
                let end = deck + Vec3::new(0., held.saturating_sub(1) as f32 * CARD_THICKNESS, 2.4);
                vec![(1, Motion::carry(start, end, 0.65))]
            }
        }
    }
}

#[derive(Component)]
pub(super) struct DeckSurface(pub DrawSource);

#[derive(Clone, Copy)]
enum Motion {
    Shuffle(card_shuffle::Packet),
    Carry(CardMove),
}

impl Motion {
    fn carry(start: Vec3, end: Vec3, lift: f32) -> Self {
        Self::Carry(
            CardMove::new(start, Transform::from_translation(end), draws::DURATION)
                .lifted(Lift::arc(lift)),
        )
    }

    fn pose(self, elapsed: f32) -> Transform {
        match self {
            Self::Shuffle(packet) => packet.pose(elapsed),
            Self::Carry(movement) => movement.pose(elapsed),
        }
    }
}

#[derive(Component)]
pub(super) struct Piece {
    operation: Operation,
    motion: Motion,
    offset: f32,
}

impl Piece {
    fn pose(&self, elapsed: f32) -> Transform {
        let mut pose = self.motion.pose(elapsed);
        pose.translation.y += self.offset;
        pose
    }
}

pub(super) fn spawn(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    context: &CardRender<'_>,
    operation: Operation,
    elapsed: f32,
) {
    let image = context.art.image(match operation.source() {
        DrawSource::Encounter => "card-back/encounter",
        _ => "card-back/player",
    });
    for (count, motion) in operation.packets() {
        let packet = tabletop_pieces::deck(
            commands,
            meshes,
            materials,
            image.clone(),
            count,
            Vec3::ZERO,
        );
        let height = count as f32 * CARD_THICKNESS;
        for (entity, offset) in [
            (packet.body, height / 2.),
            (packet.top, height + DECK_BACK_GAP),
        ] {
            let piece = Piece {
                operation,
                motion,
                offset,
            };
            let pose = piece.pose(elapsed);
            commands.entity(entity).insert((
                Name::new("Face-down deck packet"),
                ScenePiece,
                Pickable::IGNORE,
                piece,
                pose,
            ));
        }
    }
}

pub(super) fn held(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    context: &CardRender<'_>,
) {
    let Some(play) = &context.view.play else {
        return;
    };
    for held in &play.pending.held_draws {
        let at = draws::deck_position(DrawSource::Investigator(held.investigator)) + Vec3::Z * 2.4;
        let packet = tabletop_pieces::deck(
            commands,
            meshes,
            materials,
            context.art.image("card-back/player"),
            held.count,
            at,
        );
        for entity in [packet.body, packet.top] {
            commands.entity(entity).insert((
                Name::new("Held face-down draw"),
                ScenePiece,
                Pickable::IGNORE,
            ));
        }
        let label = scene::label(
            commands,
            context,
            format!("Draw in progress · {} face down", held.count),
            at + Vec3::Z * 1.05,
            false,
        );
        commands.entity(label).insert(ScenePiece);
    }
}

pub(super) fn animate(
    table: Res<Table>,
    mut packets: Query<(&Piece, &mut Transform)>,
    mut decks: Query<(&DeckSurface, &mut Visibility)>,
) {
    let current = table.presentation.deck_motion();
    for (piece, mut transform) in &mut packets {
        if let Some((operation, elapsed)) = current
            && operation == piece.operation
        {
            *transform = piece.pose(elapsed);
        }
    }
    for (deck, mut visible) in &mut decks {
        *visible = if current.is_some_and(|(operation, _)| matches!(operation, Operation::Shuffle { source, .. } if source == deck.0)) { Visibility::Hidden } else { Visibility::Inherited };
    }
}
