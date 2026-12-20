//! The one list cursor: a row index moved by the list actions and kept on a
//! row. Each list keeps its own index; which actions reach it is its table's.

use super::actions::Act;

/// Rows a page moves.
pub const PAGE: usize = 10;

/// Move `at` over a list of `len` rows by `act`, staying on a row. False when
/// `act` does not move a cursor.
pub fn step(at: &mut usize, act: Act, len: usize) -> bool {
    let last = len.saturating_sub(1);
    *at = match act {
        Act::Down => at.saturating_add(1),
        Act::Up => at.saturating_sub(1),
        Act::PageDown => at.saturating_add(PAGE),
        Act::PageUp => at.saturating_sub(PAGE),
        Act::First => 0,
        Act::Last => last,
        _ => return false,
    }
    .min(last);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cursor_stays_on_a_row() {
        let mut at = 2;
        let moves = [Act::Down, Act::Down, Act::PageUp, Act::Up, Act::Last];
        let seen: Vec<usize> = moves
            .iter()
            .map(|&a| {
                step(&mut at, a, 4);
                at
            })
            .collect();
        assert_eq!(seen, [3, 3, 0, 0, 3]);
        assert!(step(&mut at, Act::Down, 0) && at == 0);
        assert!(!step(&mut at, Act::Submit, 4));
    }
}
