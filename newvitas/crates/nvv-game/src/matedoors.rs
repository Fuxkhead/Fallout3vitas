//! When a companion opens a shut door. Dogmeat may open doors by his record, and any door he
//! happened to walk at swung open for him, ahead of the player who had not touched it (the
//! player, 2026-12-31). A companion follows: it opens a door to come after the player and leaves
//! the rest to the player. Not to get at an enemy either: nothing found says the original's
//! companions do that (the player's wish, 2026-12-31).
//!
//! In a fight one held at a shut door does not walk at it, so there the player straight
//! beyond it is enough: Fawkes stood at one in Vault 87 while the player was shot behind it.

use glam::Vec2;

/// A companion farther from the player than this has been left behind, whatever stands
/// between them, units [design].
const LEFT_BEHIND: f32 = 350.0;

/// Whether a companion at `me`, the player at `player`, opens the shut door at `door`.
/// `way`: the walk it is on goes through that door; `at_it`: it is walking at it;
/// `fighting`: it is in a fight, so its walk may lead to an enemy and not to the player.
pub fn opens(me: Vec2, player: Vec2, door: Vec2, way: bool, at_it: bool, fighting: bool) -> bool {
    let (to_door, to_player) = (door - me, player - me);
    let farther = to_player.length() > to_door.length();
    let straight = to_door.normalize_or_zero().dot(to_player.normalize_or_zero());
    if fighting {
        return farther && straight > 0.7;
    }
    if way {
        return farther || to_player.length() > LEFT_BEHIND;
    }
    // Straight behind the door, not along the wall it is in.
    at_it && farther && straight > 0.85
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_companion_opens_a_door_after_the_player_and_none_ahead() {
        let v = Vec2::new;
        let door = v(200.0, 0.0);
        // Running ahead at a door, the player behind it or beside it: shut.
        assert!(!opens(v(100.0, 0.0), v(0.0, 0.0), door, false, true, false));
        assert!(!opens(v(100.0, 0.0), v(100.0, 80.0), door, false, true, false));
        // Past a door in a corridor's wall, the player farther along: shut.
        assert!(!opens(v(140.0, 60.0), v(500.0, 60.0), door, false, true, false));
        // The player went through and it fell shut: opened.
        assert!(opens(v(100.0, 0.0), v(320.0, 10.0), door, false, true, false));
        assert!(opens(v(100.0, 0.0), v(200.0, 300.0), door, true, false, false));
        // Left behind, its way through the door.
        assert!(opens(v(190.0, 0.0), v(-300.0, 0.0), door, true, false, false));
        // In a fight: not at an enemy beyond, with the player on this side; to the player, yes.
        assert!(!opens(v(100.0, 0.0), v(0.0, 0.0), door, true, true, true));
        assert!(!opens(v(100.0, 0.0), v(-600.0, 0.0), door, true, true, true));
        assert!(opens(v(100.0, 0.0), v(500.0, 0.0), door, false, false, true));
        assert!(!opens(v(100.0, 0.0), v(90.0, 0.0), door, true, true, false));
    }
}
